fn part4_dual_dataspace_router(
    rules: Vec<LaneRoutingRule>,
) -> (DataSpaceId, DataSpaceId, ConfigLaneRouter) {
    let first = DataSpaceId::new(7);
    let second = DataSpaceId::new(8);
    let router = ConfigLaneRouter::new(
        universal_lane_policy(LaneId::SINGLE, rules),
        dataspace_catalog(&[(first, "acme"), (second, "bank")]),
        catalog_with_lane_dataspaces(&[
            (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            (LaneId::new(2), first),
            (LaneId::new(3), second),
        ]),
    );
    (first, second, router)
}

fn part4_private_dual_dataspace_router() -> (DataSpaceId, DataSpaceId, ConfigLaneRouter) {
    let first = DataSpaceId::new(7);
    let second = DataSpaceId::new(8);
    let router = ConfigLaneRouter::new(
        LaneRoutingPolicy {
            default_lane: LaneId::new(2),
            default_dataspace: first,
            rules: Vec::new(),
        },
        dataspace_catalog(&[(first, "acme"), (second, "bank")]),
        catalog_with_lane_dataspaces(&[(LaneId::new(2), first), (LaneId::new(3), second)]),
    );
    (first, second, router)
}

fn part4_strict_amx_metadata(value: &'static str) -> Metadata {
    let mut metadata = Metadata::default();
    metadata.insert(
        AMX_POLICY_METADATA_KEY.parse().expect("amx policy key"),
        iroha_primitives::json::Json::new(value),
    );
    metadata
}

fn part4_mixed_domain_registrations() -> Vec<InstructionBox> {
    vec![
        domain_reg("merchant", "acme", "domain id"),
        domain_reg("treasury", "bank", "domain id"),
    ]
}

fn part4_mixed_dataspace_permissions(
    authority: &AccountId,
    first: DataSpaceId,
    second: DataSpaceId,
) -> Vec<InstructionBox> {
    let first_permission: Permission = CanPublishSpaceDirectoryManifest { dataspace: first }.into();
    let second_permission: Permission =
        CanPublishSpaceDirectoryManifest { dataspace: second }.into();
    vec![
        InstructionBox::from(Grant::account_permission(
            first_permission,
            authority.clone(),
        )),
        InstructionBox::from(Revoke::account_permission(
            second_permission,
            authority.clone(),
        )),
    ]
}

fn part4_account_rule_router(alice: &AccountId, bob: &AccountId) -> ConfigLaneRouter {
    let rules = [(alice, 1_u32), (bob, 2_u32)]
        .into_iter()
        .map(|(account, id)| LaneRoutingRule {
            lane: LaneId::new(id),
            dataspace: Some(DataSpaceId::new(u64::from(id))),
            matcher: LaneRoutingMatcher {
                account: Some(account.to_string()),
                instruction: None,
                description: None,
            },
        })
        .collect();
    ConfigLaneRouter::new(
        universal_lane_policy(LaneId::SINGLE, rules),
        dataspace_catalog(&[(DataSpaceId::new(1), "alice"), (DataSpaceId::new(2), "bob")]),
        catalog_with_lane_dataspaces(&[
            (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            (LaneId::new(1), DataSpaceId::new(1)),
            (LaneId::new(2), DataSpaceId::new(2)),
        ]),
    )
}

fn part4_scope_router() -> (DataSpaceId, LaneId, ConfigLaneRouter) {
    let dataspace = DataSpaceId::new(10);
    let lane = LaneId::new(3);
    let router = ConfigLaneRouter::new(
        universal_lane_policy(LaneId::SINGLE, Vec::new()),
        dataspace_catalog(&[(dataspace, "paynet")]),
        catalog_with_lane_dataspaces(&[
            (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            (lane, dataspace),
        ]),
    );
    (dataspace, lane, router)
}

fn part4_alias_rule_router(
    account_matcher: &str,
    lane: LaneId,
) -> (DataSpaceId, DataSpaceCatalog, ConfigLaneRouter) {
    let dataspace = DataSpaceId::new(10);
    let catalog = dataspace_catalog(&[(dataspace, "paynet")]);
    let router = ConfigLaneRouter::new(
        universal_single_rule_policy(
            LaneId::SINGLE,
            lane,
            Some(dataspace),
            Some(account_matcher.to_string()),
            None,
        ),
        catalog.clone(),
        catalog_with_lane_dataspaces(&[
            (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            (lane, dataspace),
        ]),
    );
    (dataspace, catalog, router)
}

struct Part4MultisigFixture {
    submitter: AccountId,
    submitter_keypair: iroha_crypto::KeyPair,
    multisig: AccountId,
    dataspace: DataSpaceId,
    lane: LaneId,
    policy: LaneRoutingPolicy,
    lane_catalog: LaneCatalog,
    catalog: DataSpaceCatalog,
    router: ConfigLaneRouter,
    proposed: Vec<InstructionBox>,
}

#[derive(Clone, Copy)]
enum Part4MultisigEncoding {
    Native,
    Custom,
}

impl Part4MultisigFixture {
    fn new() -> Self {
        let (submitter, submitter_keypair) = gen_account_in("wonderland");
        let (multisig, _) = gen_account_in("wonderland");
        let (target, _) = gen_account_in("wonderland");
        let dataspace = DataSpaceId::new(10);
        let lane = LaneId::new(2);
        let catalog = dataspace_catalog(&[(dataspace, "restricted")]);
        let lane_catalog = catalog_with_lane_dataspaces(&[
            (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            (lane, dataspace),
        ]);
        let policy = universal_lane_policy(LaneId::SINGLE, Vec::new());
        let router = ConfigLaneRouter::new(policy.clone(), catalog.clone(), lane_catalog.clone());
        let proposed = vec![InstructionBox::from(Register::account(
            Account::new(target).with_label(Some(account_alias("retail@restricted", &catalog))),
        ))];
        Self {
            submitter,
            submitter_keypair,
            multisig,
            dataspace,
            lane,
            policy,
            lane_catalog,
            catalog,
            router,
            proposed,
        }
    }

    fn new_contract(trigger_name: &str, nonce: u64) -> Self {
        let (submitter, submitter_keypair) = gen_account_in("submitter");
        let (multisig, _) = gen_account_in("multisig");
        let (policy, catalog, lane_catalog, router) = three_dataspace_contract_router();
        let dataspace = DataSpaceId::new(9);
        let lane = LaneId::new(4);
        let proposed = vec![
            sample_contract_trigger_registration(&multisig, trigger_name, dataspace, nonce),
            InstructionBox::from(iroha_data_model::isi::ExecuteTrigger::new(
                trigger_name.parse().expect("trigger id"),
            )),
        ];
        Self {
            submitter,
            submitter_keypair,
            multisig,
            dataspace,
            lane,
            policy,
            lane_catalog,
            catalog,
            router,
            proposed,
        }
    }

    fn transaction(&self, instructions: Vec<InstructionBox>) -> AcceptedTransaction<'static> {
        sample_transaction(
            &self.submitter,
            self.submitter_keypair.private_key(),
            instructions,
        )
    }

    fn proposal_hash(&self) -> HashOf<Vec<InstructionBox>> {
        HashOf::new(&self.proposed)
    }

    fn proposal_transaction(
        &self,
        encoding: Part4MultisigEncoding,
    ) -> AcceptedTransaction<'static> {
        let proposal = MultisigPropose::new(self.multisig.clone(), self.proposed.clone(), None);
        let instruction = match encoding {
            Part4MultisigEncoding::Native => InstructionBox::from(proposal),
            Part4MultisigEncoding::Custom => InstructionBox::from(CustomInstruction::new(
                iroha_primitives::json::Json::new(MultisigInstructionBox::Propose(proposal)),
            )),
        };
        self.transaction(vec![instruction])
    }

    fn approval_transaction(
        &self,
        encoding: Part4MultisigEncoding,
    ) -> AcceptedTransaction<'static> {
        let approval = MultisigApprove::new(self.multisig.clone(), self.proposal_hash());
        let instruction = match encoding {
            Part4MultisigEncoding::Native => InstructionBox::from(approval),
            Part4MultisigEncoding::Custom => InstructionBox::from(CustomInstruction::new(
                iroha_primitives::json::Json::new(MultisigInstructionBox::Approve(approval)),
            )),
        };
        self.transaction(vec![instruction])
    }

    fn proposal_and_approval_transaction(&self) -> AcceptedTransaction<'static> {
        let proposal_hash = self.proposal_hash();
        self.transaction(vec![
            InstructionBox::from(MultisigPropose::new(
                self.multisig.clone(),
                self.proposed.clone(),
                None,
            )),
            InstructionBox::from(MultisigApprove::new(self.multisig.clone(), proposal_hash)),
        ])
    }

    fn state(
        &self,
        entries: &[(
            AccountId,
            crate::nexus::space_directory::AccountScopeDirectoryEntry,
        )],
    ) -> crate::state::State {
        let state = state_with_account_scope_entries(entries, self.catalog.clone());
        state.nexus.write().lane_catalog = self.lane_catalog.clone();
        state
    }

    fn contract_state(&self) -> crate::state::State {
        self.state(&[
            (
                self.submitter.clone(),
                account_scope_entry(DataSpaceId::new(7)),
            ),
            (
                self.multisig.clone(),
                account_scope_entry(DataSpaceId::new(8)),
            ),
        ])
    }

    fn expected_route(&self) -> RoutingDecision {
        RoutingDecision::new(self.lane, self.dataspace)
    }

    fn expected_plan(&self) -> RoutingPlan {
        RoutingPlan::single(self.expected_route())
    }

    fn assert_deferred(&self, tx: &AcceptedTransaction<'_>, message: &str) {
        assert_eq!(
            self.router.try_route_without_state(tx).expect(message),
            None
        );
    }

    fn assert_route_with_world(
        &self,
        tx: &AcceptedTransaction<'_>,
        state: &crate::state::State,
        route_message: &str,
        validation_message: &str,
    ) {
        assert_eq!(
            self.router
                .try_route_with_view(tx, &state.view())
                .expect(route_message),
            self.expected_route()
        );
        assert_eq!(
            evaluate_policy_with_catalog_and_world(
                &self.policy,
                self.router.lane_catalog.as_ref(),
                &state.view().nexus().dataspace_catalog,
                tx,
                state.view().world(),
            )
            .expect(validation_message),
            self.expected_route()
        );
    }

    fn assert_plan_with_world(
        &self,
        tx: &AcceptedTransaction<'_>,
        state: &crate::state::State,
        route_message: &str,
        validation_message: &str,
    ) {
        assert_eq!(
            self.router
                .try_route_plan_with_view(tx, &state.view())
                .expect(route_message),
            self.expected_plan()
        );
        assert_eq!(
            evaluate_policy_plan_with_catalog_and_world(
                &self.policy,
                self.router.lane_catalog.as_ref(),
                &state.view().nexus().dataspace_catalog,
                tx,
                state.view().world(),
            )
            .expect(validation_message),
            self.expected_plan()
        );
    }

    fn install_proposal_state(
        &self,
        state: &mut crate::state::State,
        proposal_hash: HashOf<Vec<InstructionBox>>,
    ) {
        let proposal_state = MultisigProposalState::new(
            self.multisig.clone(),
            proposal_hash,
            self.proposed.clone(),
            1,
            10_000,
            BTreeSet::new(),
            None,
        );
        state.world.smart_contract_state_mut_for_testing().insert(
            multisig_proposal_state_key(&self.multisig, &proposal_hash),
            norito::to_bytes(&proposal_state).expect("proposal state should encode"),
        );
    }
}

#[test]
fn strict_amx_policy_rejects_cross_dataspace_primary_alias_compare_and_set() {
    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let (first_dataspace, second_dataspace, router) = part4_dual_dataspace_router(Vec::new());
    let instruction = CompareAndSetPrimaryAccountAlias::new(
        authority_id.clone(),
        Some(resolved_account_alias("merchant@acme", first_dataspace)),
        Some(resolved_account_alias("merchant@bank", second_dataspace)),
    );
    let tx = sample_transaction_with_metadata(
        &authority_id,
        authority_keypair.private_key(),
        vec![InstructionBox::from(instruction)],
        part4_strict_amx_metadata(AMX_POLICY_REJECT_CROSS_DATASPACE),
    );

    assert_eq!(
        router.try_route_plan(&tx),
        Err(conflicting_target_error(first_dataspace, second_dataspace,))
    );
}

#[test]
fn mixed_domain_write_targets_keep_object_dataspaces_over_rule_dataspace() {
    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let first_dataspace = DataSpaceId::new(7);
    let (first_dataspace, second_dataspace, router) =
        part4_dual_dataspace_router(vec![LaneRoutingRule {
            lane: LaneId::new(2),
            dataspace: Some(first_dataspace),
            matcher: LaneRoutingMatcher {
                account: None,
                instruction: Some("register::domain".to_owned()),
                description: None,
            },
        }]);
    let tx = sample_transaction(
        &authority_id,
        authority_keypair.private_key(),
        part4_mixed_domain_registrations(),
    );

    let plan = router
        .try_route_plan(&tx)
        .expect("matched rules must not override AMX participant dataspaces");
    let RoutingPlan::NativeAmx(plan) = plan else {
        panic!("mixed domain writes should build a native AMX plan");
    };
    assert_eq!(
        plan.participants
            .iter()
            .map(|leg| leg.route.dataspace_id)
            .collect::<Vec<_>>(),
        vec![first_dataspace, second_dataspace]
    );
}

#[test]
fn strict_amx_policy_rejects_mixed_domain_write_targets() {
    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let (first_dataspace, second_dataspace, router) = part4_dual_dataspace_router(Vec::new());
    let tx = sample_transaction_with_metadata(
        &authority_id,
        authority_keypair.private_key(),
        part4_mixed_domain_registrations(),
        part4_strict_amx_metadata(AMX_POLICY_REJECT_CROSS_DATASPACE),
    );

    assert_eq!(
        router.try_route(&tx),
        Err(conflicting_target_error(first_dataspace, second_dataspace,))
    );
}

#[test]
fn strict_amx_policy_rejects_mixed_proved_overlay_write_targets() {
    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let (first_dataspace, second_dataspace, router) = part4_dual_dataspace_router(Vec::new());
    let tx = sample_executable_transaction_with_metadata(
        &authority_id,
        authority_keypair.private_key(),
        sample_proved_executable(part4_mixed_domain_registrations()),
        part4_strict_amx_metadata(AMX_POLICY_REJECT_CROSS_DATASPACE),
    );

    assert_eq!(
        router.try_route(&tx),
        Err(conflicting_target_error(first_dataspace, second_dataspace,))
    );
}

#[test]
fn strict_amx_policy_value_is_trimmed_and_case_insensitive() {
    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let (first_dataspace, second_dataspace, router) = part4_dual_dataspace_router(Vec::new());
    let tx = sample_transaction_with_metadata(
        &authority_id,
        authority_keypair.private_key(),
        part4_mixed_domain_registrations(),
        part4_strict_amx_metadata("  ReJeCt_CrOsS_DaTaSpAcE  "),
    );

    assert_eq!(
        router.try_route(&tx),
        Err(conflicting_target_error(first_dataspace, second_dataspace,))
    );
}

#[test]
fn strict_amx_policy_rejects_mixed_dataspace_scoped_permissions() {
    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let (first_dataspace, second_dataspace, router) = part4_dual_dataspace_router(Vec::new());
    let tx = sample_transaction_with_metadata(
        &authority_id,
        authority_keypair.private_key(),
        part4_mixed_dataspace_permissions(&authority_id, first_dataspace, second_dataspace),
        part4_strict_amx_metadata(AMX_POLICY_REJECT_CROSS_DATASPACE),
    );

    assert_eq!(
        router.try_route(&tx),
        Err(RoutingResolveError::ConflictingDataspaceScopedPermissions {
            first_dataspace_id: first_dataspace,
            second_dataspace_id: second_dataspace,
        })
    );
}

#[test]
fn mixed_dataspace_scoped_permissions_without_universal_lane_fail_closed() {
    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let (first_dataspace, second_dataspace, router) = part4_private_dual_dataspace_router();
    let tx = sample_transaction(
        &authority_id,
        authority_keypair.private_key(),
        part4_mixed_dataspace_permissions(&authority_id, first_dataspace, second_dataspace),
    );

    assert_eq!(
        router.try_route(&tx),
        Err(RoutingResolveError::NoLaneForDataspace {
            dataspace_id: DataSpaceId::UNIVERSAL,
        })
    );
}

#[test]
fn mixed_domain_write_targets_do_not_require_universal_lane() {
    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let (first_dataspace, _second_dataspace, router) = part4_private_dual_dataspace_router();
    let tx = sample_transaction(
        &authority_id,
        authority_keypair.private_key(),
        part4_mixed_domain_registrations(),
    );

    let plan = router
        .try_route_plan(&tx)
        .expect("native AMX should coordinate on a participant route");
    let RoutingPlan::NativeAmx(plan) = plan else {
        panic!("mixed domain writes should build a native AMX plan");
    };
    assert_eq!(
        plan.coordinator.route,
        RoutingDecision::new(LaneId::new(2), first_dataspace)
    );
    assert_eq!(plan.participants.len(), 2);
}

#[test]
fn account_rule_takes_precedence_over_transfer_destination_rule() {
    let (uae_sender_id, uae_sender_keypair) = gen_account_in("uae");
    let (bank_sender_id, bank_sender_keypair) = gen_account_in("banka");
    let (acme_receiver_id, _) = gen_account_in("acme");

    let policy = universal_lane_policy(
        LaneId::SINGLE,
        vec![
            LaneRoutingRule {
                lane: LaneId::new(2),
                dataspace: None,
                matcher: LaneRoutingMatcher {
                    account: Some("*@uae.universal".to_string()),
                    instruction: Some("transfer".to_string()),
                    description: None,
                },
            },
            LaneRoutingRule {
                lane: LaneId::new(1),
                dataspace: None,
                matcher: LaneRoutingMatcher {
                    account: None,
                    instruction: Some("transfer::asset@acme.universal".to_string()),
                    description: None,
                },
            },
        ],
    );

    let lane_catalog = catalog_with_lanes(&[LaneId::SINGLE, LaneId::new(1), LaneId::new(2)]);
    let router = ConfigLaneRouter::new(policy, DataSpaceCatalog::default(), lane_catalog);

    let asset_definition: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("uae", "universal").unwrap(),
        "aed".parse().unwrap(),
    );
    let uae_transfer = Transfer::asset_quantity(
        AssetId::of(asset_definition.clone(), uae_sender_id.clone()),
        1_u32,
        acme_receiver_id.clone(),
    );
    let bank_transfer = Transfer::asset_quantity(
        AssetId::of(asset_definition, bank_sender_id.clone()),
        1_u32,
        acme_receiver_id.clone(),
    );

    let uae_tx = sample_transaction(
        &uae_sender_id,
        uae_sender_keypair.private_key(),
        vec![InstructionBox::from(uae_transfer)],
    );
    let bank_tx = sample_transaction(
        &bank_sender_id,
        bank_sender_keypair.private_key(),
        vec![InstructionBox::from(bank_transfer)],
    );

    let catalog = DataSpaceCatalog::default();
    let state = state_with_account_aliases(
        &[
            (
                uae_sender_id.clone(),
                account_alias("central@uae.universal", &catalog),
            ),
            (
                bank_sender_id.clone(),
                account_alias("settler@banka.universal", &catalog),
            ),
            (
                acme_receiver_id.clone(),
                account_alias("merchant@acme.universal", &catalog),
            ),
        ],
        catalog,
    );
    install_router_nexus(&state, &router);
    let uae_decision = router.route_with_view(&uae_tx, &state.view());
    let bank_decision = router.route_with_view(&bank_tx, &state.view());
    assert_eq!(uae_decision.lane_id, LaneId::new(2));
    assert_eq!(bank_decision.lane_id, LaneId::new(1));
}

#[test]
fn matches_dataspace_root_account_alias_scope_rule() {
    let (dataspace_id, dataspace_keypair) = gen_account_in("wonderland");
    let (domain_id, domain_keypair) = gen_account_in("wonderland");
    let (_, catalog, router) = part4_alias_rule_router("*@paynet", LaneId::new(1));

    let dataspace_tx = sample_transaction(
        &dataspace_id,
        dataspace_keypair.private_key(),
        vec![domain_reg("paynet-match", "universal", "domain id")],
    );
    let domain_tx = sample_transaction(
        &domain_id,
        domain_keypair.private_key(),
        vec![domain_reg("banka-no-match", "universal", "domain id")],
    );

    let state = state_with_account_aliases(
        &[
            (
                dataspace_id.clone(),
                account_alias("issuer@paynet", &catalog),
            ),
            (
                domain_id.clone(),
                account_alias("operator@banka.paynet", &catalog),
            ),
        ],
        catalog,
    );
    install_router_nexus(&state, &router);

    assert_eq!(
        router.route_with_view(&dataspace_tx, &state.view()),
        RoutingDecision::new(LaneId::new(1), DataSpaceId::new(10))
    );
    assert_eq!(
        router.route_with_view(&domain_tx, &state.view()),
        RoutingDecision::new(LaneId::new(1), DataSpaceId::new(10))
    );
}

#[test]
fn try_route_with_view_resolves_against_same_state_catalog_snapshot() {
    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let lane_id = LaneId::new(2);
    let (dataspace_id, catalog, configured_router) = part4_alias_rule_router("*@paynet", lane_id);
    let state_lane_catalog = configured_router.lane_catalog.as_ref().clone();
    let policy = configured_router.policy.as_ref().clone();

    let stale_router_lane_catalog =
        catalog_with_lane_dataspaces(&[(LaneId::SINGLE, DataSpaceId::UNIVERSAL)]);
    let router = ConfigLaneRouter::new(
        policy,
        DataSpaceCatalog::default(),
        stale_router_lane_catalog,
    );
    let tx = sample_transaction(
        &authority_id,
        authority_keypair.private_key(),
        vec![domain_reg("state-catalog-route", "universal", "domain id")],
    );
    let state = state_with_account_aliases(
        &[(
            authority_id.clone(),
            account_alias("operator@paynet", &catalog),
        )],
        catalog,
    );
    {
        let mut nexus = state.nexus.write();
        nexus.routing_policy = router.policy.as_ref().clone();
        nexus.lane_catalog = state_lane_catalog;
    }

    let decision = router
        .try_route_with_view(&tx, &state.view())
        .expect("state-aware routing must resolve against the same state catalogs it matched");

    assert_eq!(decision, RoutingDecision::new(lane_id, dataspace_id));
}

#[test]
fn legacy_bare_domain_account_scope_does_not_match() {
    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let (_, catalog, router) = part4_alias_rule_router("*@banka", LaneId::new(1));

    let tx = sample_transaction(
        &authority_id,
        authority_keypair.private_key(),
        vec![domain_reg("legacy-no-match", "universal", "domain id")],
    );
    let state = state_with_account_aliases(
        &[(
            authority_id.clone(),
            account_alias("operator@banka.paynet", &catalog),
        )],
        catalog,
    );

    assert_eq!(
        router.route_with_view(&tx, &state.view()),
        RoutingDecision::default()
    );
}

#[test]
fn resolve_query_routing_decision_matches_authority_rule() {
    let (alice_id, _) = gen_account_in("wonderland");
    let policy = universal_single_rule_policy(
        LaneId::new(0),
        LaneId::new(2),
        Some(DataSpaceId::new(2)),
        Some(alice_id.to_string()),
        None,
    );
    let lane_catalog = catalog_with_lane_dataspaces(&[
        (LaneId::new(0), DataSpaceId::UNIVERSAL),
        (LaneId::new(2), DataSpaceId::new(2)),
    ]);
    let dataspace_catalog = DataSpaceCatalog::new(vec![
        iroha_data_model::nexus::DataSpaceMetadata {
            id: DataSpaceId::UNIVERSAL,
            alias: "universal".to_owned(),
            ..Default::default()
        },
        iroha_data_model::nexus::DataSpaceMetadata {
            id: DataSpaceId::new(2),
            alias: "ds2".to_owned(),
            ..Default::default()
        },
    ])
    .expect("dataspace catalog");

    let decision =
        resolve_query_routing_decision(&policy, &lane_catalog, &dataspace_catalog, &alice_id, None)
            .expect("query route must resolve");

    assert_eq!(
        decision,
        RoutingDecision::new(LaneId::new(2), DataSpaceId::new(2))
    );
}

#[test]
fn resolve_query_routing_decision_ignores_instruction_matchers() {
    let (alice_id, _) = gen_account_in("wonderland");
    let policy = universal_single_rule_policy(
        LaneId::new(0),
        LaneId::new(1),
        Some(DataSpaceId::new(1)),
        Some(alice_id.to_string()),
        Some("mint".to_owned()),
    );
    let lane_catalog = catalog_with_lane_dataspaces(&[
        (LaneId::new(0), DataSpaceId::UNIVERSAL),
        (LaneId::new(1), DataSpaceId::new(1)),
    ]);
    let dataspace_catalog = DataSpaceCatalog::new(vec![
        iroha_data_model::nexus::DataSpaceMetadata {
            id: DataSpaceId::UNIVERSAL,
            alias: "universal".to_owned(),
            ..Default::default()
        },
        iroha_data_model::nexus::DataSpaceMetadata {
            id: DataSpaceId::new(1),
            alias: "ds1".to_owned(),
            ..Default::default()
        },
    ])
    .expect("dataspace catalog");

    let decision =
        resolve_query_routing_decision(&policy, &lane_catalog, &dataspace_catalog, &alice_id, None)
            .expect("query route must resolve");

    assert_eq!(
        decision,
        RoutingDecision::new(LaneId::new(0), DataSpaceId::UNIVERSAL)
    );
}

#[test]
fn resolve_query_routing_decision_rejects_autoscale_owned_default_lane_without_state() {
    let (alice_id, _) = gen_account_in("wonderland");
    let policy = universal_lane_policy(LaneId::new(1), Vec::new());
    let lane_catalog = lane_catalog_from_configs(vec![
        default_lane_config(),
        autoscale_elastic_lane_config(LaneId::new(1), DataSpaceId::UNIVERSAL, 7),
    ]);

    assert_eq!(
        resolve_query_routing_decision(
            &policy,
            &lane_catalog,
            &DataSpaceCatalog::default(),
            &alice_id,
            None,
        ),
        Err(autoscale_default_error(LaneId::new(1))),
        "state-free query routing must not accept autoscale-owned default lanes"
    );
}

#[test]
fn resolve_query_routing_decision_rejects_autoscale_owned_rule_lane_without_state() {
    let (alice_id, _) = gen_account_in("wonderland");
    let policy = universal_single_rule_policy(
        LaneId::SINGLE,
        LaneId::new(1),
        Some(DataSpaceId::UNIVERSAL),
        Some(alice_id.to_string()),
        None,
    );
    let lane_catalog = lane_catalog_from_configs(vec![
        default_lane_config(),
        autoscale_elastic_lane_config(LaneId::new(1), DataSpaceId::UNIVERSAL, 7),
    ]);

    assert_eq!(
        resolve_query_routing_decision(
            &policy,
            &lane_catalog,
            &DataSpaceCatalog::default(),
            &alice_id,
            None,
        ),
        Err(autoscale_rule_error(LaneId::new(1))),
        "state-free query routing must not accept autoscale-owned explicit rule lanes"
    );
}

#[test]
fn dataspace_scoped_permission_grant_routes_by_permission_dataspace() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let dataspace = DataSpaceId::new(7);
    let lane = LaneId::new(3);
    let policy = universal_single_rule_policy(
        LaneId::SINGLE,
        LaneId::new(1),
        Some(DataSpaceId::new(1)),
        Some(alice_id.to_string()),
        None,
    );
    let lane_catalog = catalog_with_lane_dataspaces(&[
        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        (lane, dataspace),
    ]);
    let dataspace_catalog = DataSpaceCatalog::new(vec![
        iroha_data_model::nexus::DataSpaceMetadata::default(),
        iroha_data_model::nexus::DataSpaceMetadata {
            id: dataspace,
            alias: "manifest".to_owned(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .expect("dataspace catalog");
    let router = ConfigLaneRouter::new(policy, dataspace_catalog, lane_catalog);
    let tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![InstructionBox::from(Grant::account_permission(
            CanPublishSpaceDirectoryManifest { dataspace },
            alice_id.clone(),
        ))],
    );

    let decision = router
        .try_route(&tx)
        .expect("dataspace-scoped permission should resolve");

    assert_eq!(decision, RoutingDecision::new(lane, dataspace));

    let uaid_scoped_tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![InstructionBox::from(Grant::account_permission(
            CanPublishSpaceDirectoryManifestForUaid {
                dataspace,
                uaid: UniversalAccountId::from_hash(Hash::new(
                    b"uaid::dataspace-scoped-permission-route",
                )),
            },
            alice_id.clone(),
        ))],
    );
    assert_eq!(
        router
            .try_route(&uaid_scoped_tx)
            .expect("UAID-scoped permission should resolve"),
        RoutingDecision::new(lane, dataspace),
    );

    let domain_scoped_tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![InstructionBox::from(Grant::account_permission(
            CanPublishSpaceDirectoryManifestForAccountDomain {
                dataspace,
                domain: DomainId::try_new("hbl", "manifest").expect("HBL manifest domain"),
            },
            alice_id.clone(),
        ))],
    );
    assert_eq!(
        router
            .try_route(&domain_scoped_tx)
            .expect("account-domain-scoped permission should resolve"),
        RoutingDecision::new(lane, dataspace),
    );

    let role_id: RoleId = "hbl_manifest_publishers".parse().expect("role id");
    let role_scoped_tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![InstructionBox::from(Grant::role_permission(
            CanPublishSpaceDirectoryManifestForAccountDomain {
                dataspace,
                domain: DomainId::try_new("hbl", "manifest").expect("HBL manifest domain"),
            },
            role_id,
        ))],
    );
    assert_eq!(
        router
            .try_route_without_state(&role_scoped_tx)
            .expect("role permission routing should resolve from its dataspace payload"),
        Some(RoutingDecision::new(lane, dataspace)),
    );
}

#[test]
fn space_directory_manifest_writes_route_by_manifest_dataspace() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let dataspace = DataSpaceId::new(10);
    let lane = LaneId::new(3);
    let policy = universal_lane_policy(LaneId::SINGLE, Vec::new());
    let lane_catalog = catalog_with_lane_dataspaces(&[
        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        (lane, dataspace),
    ]);
    let dataspace_catalog = dataspace_catalog(&[(dataspace, "sbp")]);
    let router = ConfigLaneRouter::new(policy.clone(), dataspace_catalog, lane_catalog.clone());
    let manifest = AssetPermissionManifest {
        version: ManifestVersion::default(),
        uaid: UniversalAccountId::from_hash(Hash::new(b"router::space-directory-publish")),
        dataspace,
        issued_ms: 0,
        activation_epoch: 0,
        expiry_epoch: None,
        entries: Vec::new(),
    };
    let tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![InstructionBox::from(PublishSpaceDirectoryManifest {
            manifest: manifest.clone(),
        })],
    );
    let expected = RoutingDecision::new(lane, dataspace);

    assert_eq!(
        router
            .try_route_without_state(&tx)
            .expect("space-directory publish should route without WSV state"),
        Some(expected)
    );
    assert_eq!(
        router
            .try_route_plan_without_state(&tx)
            .expect("space-directory publish plan should route without WSV state")
            .map(|plan| plan.coordinator_route()),
        Some(expected)
    );
    assert_eq!(
        evaluate_policy_with_catalog(
            &policy,
            &lane_catalog,
            router.dataspace_catalog.as_ref(),
            &tx,
        )
        .expect("validation routing should match queue routing"),
        expected
    );
}

#[test]
fn mixed_activation_followups_plan_routes_space_directory_publish_to_private_lane() {
    let (submitter_id, submitter_keypair) = gen_account_in("wonderland");
    let dataspace = DataSpaceId::new(10);
    let lane = LaneId::new(3);
    let policy = universal_lane_policy(LaneId::SINGLE, Vec::new());
    let lane_catalog = catalog_with_lane_dataspaces(&[
        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        (lane, dataspace),
    ]);
    let router = ConfigLaneRouter::new(
        policy,
        dataspace_catalog(&[(dataspace, "sbp")]),
        lane_catalog,
    );
    let manifest = AssetPermissionManifest {
        version: ManifestVersion::default(),
        uaid: UniversalAccountId::from_hash(Hash::new(b"router::activation-followup")),
        dataspace,
        issued_ms: 0,
        activation_epoch: 0,
        expiry_epoch: None,
        entries: Vec::new(),
    };
    let tx = sample_transaction(
        &submitter_id,
        submitter_keypair.private_key(),
        vec![
            domain_reg("activation-followup", "universal", "domain id"),
            InstructionBox::from(PublishSpaceDirectoryManifest { manifest }),
        ],
    );

    let plan = router
        .try_route_plan(&tx)
        .expect("mixed activation follow-up plan should resolve");
    let RoutingPlan::NativeAmx(plan) = plan else {
        panic!("mixed universal and SBP follow-ups should build a native AMX plan");
    };

    assert_eq!(
        plan.coordinator.route,
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
    );
    assert!(
        plan.participants
            .iter()
            .any(|leg| leg.route == RoutingDecision::new(lane, dataspace)),
        "SBP publish leg must be retained in the routing plan"
    );
}

#[test]
fn account_permission_grant_routes_by_destination_account_policy() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (bob_id, _) = gen_account_in("wonderland");
    let router = part4_account_rule_router(&alice_id, &bob_id);
    let tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![InstructionBox::from(Grant::account_permission(
            iroha_executor_data_model::permission::account::CanModifyAccountMetadata {
                account: alice_id.clone(),
            },
            bob_id.clone(),
        ))],
    );

    let decision = router
        .try_route(&tx)
        .expect("account permission should route to destination account lane");

    assert_eq!(
        decision,
        RoutingDecision::new(LaneId::new(2), DataSpaceId::new(2))
    );
}

#[derive(Clone, Copy)]
enum AssetDefinitionPermissionChange {
    Grant,
    Revoke,
}

fn assert_asset_definition_permission_route(change: AssetDefinitionPermissionChange) {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (bob_id, _) = gen_account_in("wonderland");
    let router = part4_account_rule_router(&alice_id, &bob_id);
    let asset_definition = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("nexus", "universal").unwrap(),
        "ds1".parse().unwrap(),
    );
    let opaque_asset_definition =
        AssetDefinitionId::parse_address_literal(&asset_definition.canonical_address())
            .expect("opaque canonical asset definition id");
    let permission = iroha_executor_data_model::permission::asset::CanTransferAssetWithDefinition {
        asset_definition: opaque_asset_definition,
    };
    let (instruction, without_state_message, route_message) = match change {
        AssetDefinitionPermissionChange::Grant => (
            InstructionBox::from(Grant::account_permission(permission, bob_id)),
            "opaque asset-definition permission should defer to state",
            "asset-definition permission should route to the asset-definition dataspace",
        ),
        AssetDefinitionPermissionChange::Revoke => (
            InstructionBox::from(Revoke::account_permission(permission, bob_id)),
            "opaque asset-definition revoke should defer to state",
            "asset-definition permission revoke should route to the asset-definition dataspace",
        ),
    };
    let tx = sample_transaction(&alice_id, alice_keypair.private_key(), vec![instruction]);
    let state = state_with_asset_definitions(
        vec![
            AssetDefinition::numeric(asset_definition)
                .with_name("ds1".to_owned())
                .build(&alice_id),
        ],
        router.dataspace_catalog.as_ref().clone(),
        router.lane_catalog.as_ref().clone(),
    );

    assert_eq!(
        router
            .try_route_without_state(&tx)
            .expect(without_state_message),
        None
    );

    let decision = router
        .try_route_with_view(&tx, &state.view())
        .expect(route_message);

    assert_eq!(
        decision,
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
    );
}

#[test]
fn asset_definition_permission_grant_routes_by_asset_definition_dataspace_policy() {
    assert_asset_definition_permission_route(AssetDefinitionPermissionChange::Grant);
}

#[test]
fn asset_definition_permission_revoke_routes_by_asset_definition_dataspace_policy() {
    assert_asset_definition_permission_route(AssetDefinitionPermissionChange::Revoke);
}

#[test]
fn asset_definition_permission_grant_routes_by_named_dataspace_alias() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (bob_id, _) = gen_account_in("wonderland");
    let router = part4_account_rule_router(&alice_id, &bob_id);
    let asset_definition = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("vault", "bob").unwrap(),
        "voucher".parse().unwrap(),
    );
    let opaque_asset_definition =
        AssetDefinitionId::parse_address_literal(&asset_definition.canonical_address())
            .expect("opaque canonical asset definition id");
    let tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![InstructionBox::from(Grant::account_permission(
            iroha_executor_data_model::permission::asset::CanTransferAssetWithDefinition {
                asset_definition: opaque_asset_definition,
            },
            alice_id.clone(),
        ))],
    );
    let state = state_with_asset_definitions(
        vec![
            AssetDefinition::numeric(asset_definition)
                .with_name("voucher".to_owned())
                .build(&bob_id),
        ],
        router.dataspace_catalog.as_ref().clone(),
        router.lane_catalog.as_ref().clone(),
    );

    assert_eq!(
        router
            .try_route_without_state(&tx)
            .expect("opaque named-dataspace permission should defer to state"),
        None
    );

    let decision = router
        .try_route_with_view(&tx, &state.view())
        .expect("named-dataspace asset permission should route to that dataspace");

    assert_eq!(
        decision,
        RoutingDecision::new(LaneId::new(2), DataSpaceId::new(2))
    );
}

#[test]
fn dataspace_scoped_permission_grant_routes_mixed_dataspaces_to_universal() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let first_dataspace = DataSpaceId::new(7);
    let second_dataspace = DataSpaceId::new(8);
    let policy = universal_lane_policy(LaneId::SINGLE, Vec::new());
    let lane_catalog = catalog_with_lane_dataspaces(&[
        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        (LaneId::new(3), first_dataspace),
        (LaneId::new(4), second_dataspace),
    ]);
    let dataspace_catalog = DataSpaceCatalog::new(vec![
        iroha_data_model::nexus::DataSpaceMetadata::default(),
        iroha_data_model::nexus::DataSpaceMetadata {
            id: first_dataspace,
            alias: "first".to_owned(),
            description: None,
            fault_tolerance: 1,
        },
        iroha_data_model::nexus::DataSpaceMetadata {
            id: second_dataspace,
            alias: "second".to_owned(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .expect("dataspace catalog");
    let router = ConfigLaneRouter::new(policy, dataspace_catalog, lane_catalog);
    let tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        part4_mixed_dataspace_permissions(&alice_id, first_dataspace, second_dataspace),
    );

    assert_eq!(
        router
            .try_route(&tx)
            .expect("mixed dataspace-scoped permissions should route to AMX coordinator"),
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
    );
}

fn assert_account_alias_permission_route(permission: Permission, message: &str) {
    let (submitter_id, submitter_keypair) = gen_account_in("wonderland");
    let (holder_id, _) = gen_account_in("wonderland");
    let (dataspace_id, lane_id, router) = part4_scope_router();
    let tx = sample_transaction(
        &submitter_id,
        submitter_keypair.private_key(),
        vec![InstructionBox::from(Grant::account_permission(
            permission, holder_id,
        ))],
    );

    assert_eq!(
        router.try_route_without_state(&tx).expect(message),
        Some(RoutingDecision::new(lane_id, dataspace_id))
    );
}

#[test]
fn account_alias_dataspace_permission_grant_routes_by_scope() {
    assert_account_alias_permission_route(
        Permission::from(CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Dataspace(DataSpaceId::new(10)),
        }),
        "dataspace alias permission should route without world state",
    );
}

#[test]
fn account_alias_domain_permission_grant_routes_by_scope() {
    assert_account_alias_permission_route(
        Permission::from(CanResolveAccountAlias {
            scope: AccountAliasPermissionScope::Domain(
                DomainId::try_new("mibank", "paynet").expect("domain id"),
            ),
        }),
        "domain alias permission should route without world state",
    );
}

#[test]
fn account_alias_resolution_delegation_routes_by_exact_scope() {
    assert_account_alias_permission_route(
        Permission::from(CanDelegateAccountAliasResolution {
            scope: AccountAliasPermissionScope::Domain(
                DomainId::try_new("mibank", "paynet").expect("domain id"),
            ),
        }),
        "alias-resolution delegation should route by its exact scope",
    );
}

#[test]
fn account_scope_directory_scope_matches_destination_account_permission_route() {
    let (submitter_id, submitter_keypair) = gen_account_in("wonderland");
    let (holder_id, _) = gen_account_in("wonderland");
    let (dataspace_id, catalog, router) = part4_alias_rule_router("*@hbl.paynet", LaneId::new(1));

    let permission = Permission::from(CanManageAccountAlias {
        scope: AccountAliasPermissionScope::Domain(
            DomainId::try_new("hbl", "paynet").expect("domain id"),
        ),
    });
    let tx = sample_transaction(
        &submitter_id,
        submitter_keypair.private_key(),
        vec![InstructionBox::from(Grant::account_permission(
            permission,
            holder_id.clone(),
        ))],
    );

    let mut scope_entry = account_scope_entry(dataspace_id);
    scope_entry.bind_domain(
        dataspace_id,
        AccountAliasDomain::from("hbl".parse::<Name>().expect("domain label")),
    );
    let state = state_with_account_scope_entries(&[(holder_id.clone(), scope_entry)], catalog);
    state.nexus.write().lane_catalog = router.lane_catalog.as_ref().clone();
    let state_view = state.view();
    assert_eq!(
        state_view
            .world()
            .account_scope_hierarchy(&holder_id)
            .expect("scope hierarchy"),
        BTreeMap::from([(
            dataspace_id,
            BTreeSet::from([DomainId::try_new("hbl", "paynet").expect("domain id")]),
        )])
    );
    assert!(account_matches_alias_scope(
        "hbl.paynet",
        &holder_id,
        &state_view
    ));

    assert_eq!(
        router.route_with_view(&tx, &state_view),
        RoutingDecision::new(LaneId::new(1), dataspace_id)
    );
}

#[test]
fn world_validation_routes_account_permission_holder_by_scope() {
    let (submitter_id, submitter_keypair) = gen_account_in("wonderland");
    let (holder_id, _) = gen_account_in("wonderland");
    let lane_id = LaneId::new(3);
    let (dataspace_id, catalog, router) = part4_alias_rule_router("*@paynet", lane_id);
    let policy = router.policy.as_ref().clone();
    let lane_catalog = router.lane_catalog.as_ref().clone();
    let permission = Permission::from(CanRegisterTrigger {
        authority: holder_id.clone(),
    });
    let tx = sample_transaction(
        &submitter_id,
        submitter_keypair.private_key(),
        vec![InstructionBox::from(Grant::account_permission(
            permission,
            holder_id.clone(),
        ))],
    );
    let scope_entry = account_scope_entry(dataspace_id);
    let state = state_with_account_scope_entries(&[(holder_id, scope_entry)], catalog);
    state.nexus.write().lane_catalog = lane_catalog.clone();
    let state_view = state.view();
    let expected = RoutingDecision::new(lane_id, dataspace_id);

    assert_eq!(
        router
            .try_route_with_view(&tx, &state_view)
            .expect("state-view routing should use account scope"),
        expected
    );
    assert_eq!(
        evaluate_policy_with_catalog_and_world(
            &policy,
            &lane_catalog,
            &state_view.nexus().dataspace_catalog,
            &tx,
            state_view.world(),
        )
        .expect("validation routing should use account scope"),
        expected
    );
}

#[test]
fn state_view_routing_uses_committed_nexus_policy_not_cached_router_policy() {
    let (submitter_id, submitter_keypair) = gen_account_in("wonderland");
    let (holder_id, _) = gen_account_in("wonderland");
    let lane_id = LaneId::new(3);
    let (dataspace_id, catalog, committed_router) = part4_alias_rule_router("*@paynet", lane_id);
    let committed_policy = committed_router.policy.as_ref().clone();
    let lane_catalog = committed_router.lane_catalog.as_ref().clone();
    let router = ConfigLaneRouter::new(
        LaneRoutingPolicy::default(),
        DataSpaceCatalog::default(),
        LaneCatalog::default(),
    );
    let permission = Permission::from(CanRegisterTrigger {
        authority: holder_id.clone(),
    });
    let tx = sample_transaction(
        &submitter_id,
        submitter_keypair.private_key(),
        vec![InstructionBox::from(Grant::account_permission(
            permission,
            holder_id.clone(),
        ))],
    );
    let scope_entry = account_scope_entry(dataspace_id);
    let state = state_with_account_scope_entries(&[(holder_id, scope_entry)], catalog);
    {
        let mut nexus = state.nexus.write();
        nexus.routing_policy = committed_policy;
        nexus.lane_catalog = lane_catalog;
    }
    let state_view = state.view();

    assert_eq!(
        router
            .try_route_plan_with_view(&tx, &state_view)
            .expect("state-view routing should use committed nexus policy")
            .coordinator_route(),
        RoutingDecision::new(lane_id, dataspace_id)
    );
    assert_eq!(
        router
            .try_route_plan_without_state(&tx)
            .expect("permission grant without a cached rule should defer to state"),
        None
    );
    assert_eq!(
        router
            .try_route_plan_with_state(&tx, &state)
            .expect("state routing should use committed nexus policy")
            .coordinator_route(),
        RoutingDecision::new(lane_id, dataspace_id)
    );
}

#[derive(Clone, Copy)]
enum AccountMetadataScopeRoute {
    Single,
    Multiple,
}

fn assert_account_metadata_scope_route(scenario: AccountMetadataScopeRoute) {
    let (submitter_id, submitter_keypair) = gen_account_in("wonderland");
    let (target_id, _) = gen_account_in("wonderland");
    let restricted = DataSpaceId::new(10);
    let (catalog, lane_catalog, scopes, expected, without_state_message, route_message) =
        match scenario {
            AccountMetadataScopeRoute::Single => (
                dataspace_catalog(&[(restricted, "restricted")]),
                catalog_with_lane_dataspaces(&[
                    (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
                    (LaneId::new(2), restricted),
                ]),
                vec![restricted],
                RoutingDecision::new(LaneId::new(2), restricted),
                "account metadata writes should defer until account scope is loaded",
                "single-scope account metadata writes should route to that dataspace",
            ),
            AccountMetadataScopeRoute::Multiple => {
                let governance = DataSpaceId::new(1);
                (
                    dataspace_catalog(&[(governance, "governance"), (restricted, "restricted")]),
                    catalog_with_lane_dataspaces(&[
                        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
                        (LaneId::new(1), governance),
                        (LaneId::new(2), restricted),
                    ]),
                    vec![governance, restricted],
                    RoutingDecision::default(),
                    "multi-scope account metadata writes should defer until scope is loaded",
                    "multi-scope account metadata writes should fall back to the default route",
                )
            }
        };
    let router = ConfigLaneRouter::new(
        universal_lane_policy(LaneId::SINGLE, Vec::new()),
        catalog.clone(),
        lane_catalog,
    );
    let tx = sample_transaction(
        &submitter_id,
        submitter_keypair.private_key(),
        vec![InstructionBox::from(RemoveKeyValue::account(
            target_id.clone(),
            "routing".parse().expect("metadata key"),
        ))],
    );

    let mut scope_entry = crate::nexus::space_directory::AccountScopeDirectoryEntry::default();
    for dataspace in scopes {
        scope_entry.ensure_dataspace(dataspace);
    }
    let state = state_with_account_scope_entries(&[(target_id, scope_entry)], catalog);
    state.nexus.write().lane_catalog = router.lane_catalog.as_ref().clone();

    assert_eq!(
        router
            .try_route_without_state(&tx)
            .expect(without_state_message),
        None
    );
    assert_eq!(
        router
            .try_route_with_view(&tx, &state.view())
            .expect(route_message),
        expected
    );
}

#[test]
fn account_metadata_write_routes_to_single_scope_dataspace_with_state() {
    assert_account_metadata_scope_route(AccountMetadataScopeRoute::Single);
}

#[test]
fn register_account_with_dataspace_label_routes_without_state() {
    let (submitter_id, submitter_keypair) = gen_account_in("wonderland");
    let (target_id, _) = gen_account_in("wonderland");
    let (dataspace_id, lane_id, catalog, _, router) =
        default_single_dataspace_router_fixture("restricted");
    let tx = sample_transaction(
        &submitter_id,
        submitter_keypair.private_key(),
        vec![InstructionBox::from(Register::account(
            Account::new(target_id)
                .with_label(Some(account_alias("merchant@restricted", &catalog))),
        ))],
    );

    assert_eq!(
        router
            .try_route_without_state(&tx)
            .expect("account registration with a dataspace label should route without state"),
        Some(RoutingDecision::new(lane_id, dataspace_id))
    );
}

#[test]
fn multisig_contract_trigger_proposal_routes_by_immutable_contract_dataspace() {
    let fixture = Part4MultisigFixture::new_contract("proposal_contract_call", 1);
    let tx = fixture.proposal_transaction(Part4MultisigEncoding::Native);
    let state = fixture.contract_state();

    assert_eq!(
        fixture
            .router
            .try_route_with_view(&tx, &state.view())
            .expect("proposal must route by the immutable contract address"),
        fixture.expected_route()
    );
    fixture.assert_plan_with_world(
        &tx,
        &state,
        "proposal plan must route by the immutable contract address",
        "world-backed proposal routing must match queue routing",
    );
    assert_eq!(
        native_amx_participant_dataspaces_with_world(
            &tx,
            &state.view().nexus().dataspace_catalog,
            state.view().world(),
        ),
        vec![fixture.dataspace]
    );
}

#[test]
fn multisig_contract_trigger_same_transaction_approval_keeps_contract_route() {
    let fixture = Part4MultisigFixture::new_contract("same_transaction_contract_call", 2);
    let tx = fixture.proposal_and_approval_transaction();
    let state = fixture.contract_state();
    fixture.assert_plan_with_world(
        &tx,
        &state,
        "sibling approval must inherit the proposal contract route",
        "world-backed sibling approval must use the contract route",
    );
    assert_eq!(
        native_amx_participant_dataspaces_with_world(
            &tx,
            &state.view().nexus().dataspace_catalog,
            state.view().world(),
        ),
        vec![fixture.dataspace],
        "the sibling approval must not add the multisig account as a participant"
    );
}

#[test]
fn multisig_contract_trigger_later_approval_reads_persisted_contract_route() {
    let fixture = Part4MultisigFixture::new_contract("persisted_contract_call", 3);
    let instructions_hash = fixture.proposal_hash();
    let tx = fixture.transaction(vec![InstructionBox::from(MultisigApprove::new(
        fixture.multisig.clone(),
        instructions_hash,
    ))]);
    let mut state = fixture.contract_state();
    fixture.install_proposal_state(&mut state, instructions_hash);
    fixture.assert_plan_with_world(
        &tx,
        &state,
        "persisted proposal must override the multisig account route",
        "world-backed approval must read the persisted contract route",
    );
}

#[test]
fn nested_trigger_instruction_and_proved_overlay_route_to_contract_dataspace() {
    let (submitter_id, submitter_keypair) = gen_account_in("submitter");
    let (_policy, catalog, lane_catalog, router) = three_dataspace_contract_router();
    let contract_dataspace = DataSpaceId::new(9);
    let inner = sample_contract_trigger_registration(
        &submitter_id,
        "nested_contract_call",
        contract_dataspace,
        4,
    );
    let proved = sample_proved_executable(vec![inner]);
    let outer = sample_trigger_registration(
        &submitter_id,
        "proved_contract_wrapper",
        Executable::Instructions(
            vec![sample_trigger_registration(
                &submitter_id,
                "instruction_contract_wrapper",
                proved,
            )]
            .into(),
        ),
    );
    let tx = sample_transaction(&submitter_id, submitter_keypair.private_key(), vec![outer]);
    let state = state_with_account_scope_entries(
        &[(submitter_id, account_scope_entry(DataSpaceId::new(7)))],
        catalog,
    );
    state.nexus.write().lane_catalog = lane_catalog;

    assert_eq!(
        router
            .try_route_without_state(&tx)
            .expect("contract-only nested trigger routing must be state-free"),
        Some(RoutingDecision::new(LaneId::new(4), contract_dataspace))
    );
    assert_eq!(
        router
            .try_route_with_view(&tx, &state.view())
            .expect("nested trigger executable must resolve recursively"),
        RoutingDecision::new(LaneId::new(4), contract_dataspace)
    );
}

#[test]
fn conflicting_nested_contract_triggers_build_amx_plan_or_fail_strictly() {
    let (submitter_id, submitter_keypair) = gen_account_in("submitter");
    let (policy, catalog, lane_catalog, router) = three_dataspace_contract_router();
    let multisig_dataspace = DataSpaceId::new(8);
    let contract_dataspace = DataSpaceId::new(9);
    let nested = vec![
        sample_contract_trigger_registration(
            &submitter_id,
            "first_nested_contract",
            multisig_dataspace,
            5,
        ),
        sample_contract_trigger_registration(
            &submitter_id,
            "second_nested_contract",
            contract_dataspace,
            6,
        ),
    ];
    let outer = sample_trigger_registration(
        &submitter_id,
        "cross_dataspace_contract_wrapper",
        Executable::Instructions(nested.into()),
    );
    let state = state_with_account_scope_entries(
        &[(
            submitter_id.clone(),
            account_scope_entry(DataSpaceId::new(7)),
        )],
        catalog,
    );
    state.nexus.write().lane_catalog = lane_catalog;
    let tx = sample_transaction(
        &submitter_id,
        submitter_keypair.private_key(),
        vec![outer.clone()],
    );

    assert_eq!(
        router
            .try_route_with_view(&tx, &state.view())
            .expect("mixed nested contract targets must use the universal coordinator"),
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
    );
    let plan = router
        .try_route_plan_with_view(&tx, &state.view())
        .expect("mixed nested contract targets must build an AMX plan");
    let RoutingPlan::NativeAmx(plan) = plan else {
        panic!("mixed nested contract targets must not collapse to a single route");
    };
    assert_eq!(
        plan.coordinator.route,
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
    );
    assert_eq!(
        plan.participants
            .iter()
            .map(|participant| participant.route.dataspace_id)
            .collect::<Vec<_>>(),
        vec![multisig_dataspace, contract_dataspace]
    );
    assert_eq!(
        native_amx_participant_dataspaces_with_world(
            &tx,
            &state.view().nexus().dataspace_catalog,
            state.view().world(),
        ),
        vec![multisig_dataspace, contract_dataspace]
    );
    assert!(matches!(
        evaluate_policy_plan_with_catalog_and_world(
            &policy,
            router.lane_catalog.as_ref(),
            &state.view().nexus().dataspace_catalog,
            &tx,
            state.view().world(),
        ),
        Ok(RoutingPlan::NativeAmx(_))
    ));

    let strict_metadata = part4_strict_amx_metadata(AMX_POLICY_REJECT_CROSS_DATASPACE);
    let strict_tx = sample_transaction_with_metadata(
        &submitter_id,
        submitter_keypair.private_key(),
        vec![outer],
        strict_metadata,
    );
    assert_eq!(
        router.try_route_plan_with_view(&strict_tx, &state.view()),
        Err(conflicting_target_error(
            multisig_dataspace,
            contract_dataspace,
        ))
    );
}

#[test]
fn non_contract_trigger_keeps_multisig_account_fallback() {
    let (submitter_id, submitter_keypair) = gen_account_in("submitter");
    let (multisig_id, _) = gen_account_in("multisig");
    let (_policy, catalog, lane_catalog, router) = three_dataspace_contract_router();
    let proposed = vec![
        sample_trigger_registration(
            &multisig_id,
            "non_contract_proved_trigger",
            sample_proved_executable(Vec::new()),
        ),
        InstructionBox::from(iroha_data_model::isi::ExecuteTrigger::new(
            "non_contract_proved_trigger".parse().expect("trigger id"),
        )),
    ];
    let tx = sample_transaction(
        &submitter_id,
        submitter_keypair.private_key(),
        vec![InstructionBox::from(MultisigPropose::new(
            multisig_id.clone(),
            proposed,
            None,
        ))],
    );
    let state = state_with_account_scope_entries(
        &[
            (submitter_id, account_scope_entry(DataSpaceId::new(7))),
            (multisig_id, account_scope_entry(DataSpaceId::new(8))),
        ],
        catalog,
    );
    state.nexus.write().lane_catalog = lane_catalog;

    assert_eq!(
        router
            .try_route_with_view(&tx, &state.view())
            .expect("targetless trigger must retain the multisig account fallback"),
        RoutingDecision::new(LaneId::new(3), DataSpaceId::new(8))
    );
}

#[test]
fn multisig_propose_routes_by_embedded_instruction_dataspace() {
    let fixture = Part4MultisigFixture::new();
    let tx = fixture.proposal_transaction(Part4MultisigEncoding::Native);
    let state = fixture.state(&[]);
    fixture.assert_deferred(&tx, "multisig proposal should defer to state-aware routing");
    fixture.assert_route_with_world(
        &tx,
        &state,
        "embedded proposal target should route to its dataspace",
        "validation routing should match proposal routing",
    );
    fixture.assert_plan_with_world(
        &tx,
        &state,
        "embedded proposal plan should route to its dataspace",
        "validation routing plan should match proposal routing plan",
    );
}

#[test]
fn multisig_propose_plan_prefers_embedded_dataspace_over_multiscope_account() {
    let fixture = Part4MultisigFixture::new();
    let tx = fixture.proposal_transaction(Part4MultisigEncoding::Native);
    let mut scope_entry = account_scope_entry(DataSpaceId::UNIVERSAL);
    scope_entry.ensure_dataspace(fixture.dataspace);
    let state = fixture.state(&[(fixture.multisig.clone(), scope_entry)]);
    fixture.assert_deferred(&tx, "multisig proposal should defer to state-aware routing");
    fixture.assert_plan_with_world(
        &tx,
        &state,
        "proposal plan should use the embedded write dataspace",
        "validation plan should use the embedded write dataspace",
    );
}

#[test]
fn multisig_same_transaction_approve_uses_sibling_proposal_route() {
    let fixture = Part4MultisigFixture::new();
    let tx = fixture.proposal_and_approval_transaction();
    let state = fixture.state(&[(
        fixture.multisig.clone(),
        account_scope_entry(DataSpaceId::UNIVERSAL),
    )]);
    fixture.assert_plan_with_world(
        &tx,
        &state,
        "same-transaction approval should use the sibling proposal route",
        "validation plan should use the sibling proposal route",
    );
}

#[test]
fn custom_multisig_propose_defers_and_routes_by_embedded_instruction_dataspace() {
    let fixture = Part4MultisigFixture::new();
    let tx = fixture.proposal_transaction(Part4MultisigEncoding::Custom);
    let state = fixture.state(&[]);
    fixture.assert_deferred(
        &tx,
        "custom multisig proposal should defer to state-aware routing",
    );
    fixture.assert_route_with_world(
        &tx,
        &state,
        "custom embedded proposal target should route to its dataspace",
        "validation routing should match custom proposal routing",
    );
}

#[test]
fn multisig_approve_routes_by_multisig_account_scope() {
    let fixture = Part4MultisigFixture::new();
    let tx = fixture.approval_transaction(Part4MultisigEncoding::Native);
    let state = fixture.state(&[(
        fixture.multisig.clone(),
        account_scope_entry(fixture.dataspace),
    )]);

    fixture.assert_deferred(&tx, "multisig approval should defer to state-aware routing");
    fixture.assert_route_with_world(
        &tx,
        &state,
        "approval should route by multisig account scope",
        "validation routing should match approval routing",
    );
}

#[test]
fn custom_multisig_approve_defers_and_routes_by_multisig_account_scope() {
    let fixture = Part4MultisigFixture::new();
    let tx = fixture.approval_transaction(Part4MultisigEncoding::Custom);
    let state = fixture.state(&[(
        fixture.multisig.clone(),
        account_scope_entry(fixture.dataspace),
    )]);

    fixture.assert_deferred(
        &tx,
        "custom multisig approval should defer to state-aware routing",
    );
    fixture.assert_route_with_world(
        &tx,
        &state,
        "custom approval should route by multisig account scope",
        "validation routing should match custom approval routing",
    );
}

#[test]
fn multisig_approve_routes_by_persisted_proposal_when_scope_is_missing() {
    let fixture = Part4MultisigFixture::new();
    let instructions_hash = fixture.proposal_hash();
    let tx = fixture.approval_transaction(Part4MultisigEncoding::Native);
    let mut state = fixture.state(&[]);
    fixture.install_proposal_state(&mut state, instructions_hash);
    fixture.assert_deferred(&tx, "multisig approval should defer to state-aware routing");
    fixture.assert_route_with_world(
        &tx,
        &state,
        "approval should route by embedded proposal target when account scope is absent",
        "validation routing should match proposal-state fallback routing",
    );
    fixture.assert_plan_with_world(
        &tx,
        &state,
        "approval plan should route by embedded proposal target",
        "validation routing plan should match proposal-state fallback routing",
    );
}

#[test]
fn multisig_approve_ignores_corrupt_proposal_state_and_uses_account_scope() {
    let fixture = Part4MultisigFixture::new();
    let instructions_hash = fixture.proposal_hash();
    let tx = fixture.approval_transaction(Part4MultisigEncoding::Native);
    let mut state = fixture.state(&[(
        fixture.multisig.clone(),
        account_scope_entry(fixture.dataspace),
    )]);
    state.world.smart_contract_state_mut_for_testing().insert(
        multisig_proposal_state_key(&fixture.multisig, &instructions_hash),
        b"not a multisig proposal state".to_vec(),
    );
    fixture.assert_deferred(&tx, "multisig approval should defer to state-aware routing");
    assert_eq!(
        fixture
            .router
            .try_route_with_view(&tx, &state.view())
            .expect("corrupt proposal state should fall back to multisig account scope"),
        fixture.expected_route()
    );
    assert_eq!(
        fixture
            .router
            .try_route_plan_with_view(&tx, &state.view())
            .expect("corrupt proposal state plan should fall back to multisig account scope"),
        fixture.expected_plan()
    );
    assert_eq!(
        evaluate_policy_plan_with_catalog_and_world(
            &fixture.policy,
            fixture.router.lane_catalog.as_ref(),
            &state.view().nexus().dataspace_catalog,
            &tx,
            state.view().world(),
        )
        .expect("validation routing should ignore corrupt proposal state")
        .coordinator_route(),
        fixture.expected_route()
    );
}
