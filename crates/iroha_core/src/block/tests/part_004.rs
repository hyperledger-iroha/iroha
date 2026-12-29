struct NexusFeeFixture {
    state: State,
    payer: AccountId,
    payer_keypair: KeyPair,
    definition: AssetDefinitionId,
    payer_asset: AssetId,
    sink_asset: AssetId,
}

impl NexusFeeFixture {
    fn validate_transaction<'state>(
        &'state self,
        chain_id: &ChainId,
        latest: &SignedBlock,
        transaction: SignedTransaction,
    ) -> (crate::state::StateBlock<'state>, ValidBlock) {
        validate_signed_test_transaction(
            &self.state,
            chain_id,
            latest,
            self.payer_keypair.private_key(),
            transaction,
        )
    }

    fn balances(&self, state_block: &crate::state::StateBlock<'_>) -> (String, String) {
        let assets = state_block.world.assets();
        let balance =
            |asset: &AssetId, message: &str| assets.get(asset).expect(message).0.to_string();
        (
            balance(&self.payer_asset, "payer balance exists"),
            balance(&self.sink_asset, "sink balance exists"),
        )
    }
}

fn nexus_fee_fixture(chain_id: &ChainId, include_sink_asset: bool) -> NexusFeeFixture {
    let (payer, payer_keypair) = gen_account_in("wonderland");
    let (sink, _) = gen_account_in("wonderland");
    let domain_id = DomainId::try_new("wonderland", "universal").unwrap();
    let definition = AssetDefinitionId::new(domain_id.clone(), "xor".parse().expect("asset name"));
    let payer_asset = AssetId::of(definition.clone(), payer.clone());
    let sink_asset = AssetId::of(definition.clone(), sink.clone());
    let mut assets = vec![Asset::new(payer_asset.clone(), Quantity::from(10_u32))];
    if include_sink_asset {
        assets.push(Asset::new(sink_asset.clone(), Quantity::zero()));
    }
    let world = test_world_with_assets(
        vec![Domain::new(domain_id).build(&payer)],
        vec![
            Account::new(payer.clone()).build(&payer),
            Account::new(sink.clone()).build(&sink),
        ],
        vec![
            AssetDefinition::numeric(definition.clone())
                .with_name("xor".to_owned())
                .build(&payer),
        ],
        assets,
        Vec::new(),
    );
    let mut state = state_with_test_lane_manifests(world, chain_id);
    configure_test_nexus_fees(&mut state, true, definition.to_string(), &sink);
    NexusFeeFixture {
        state,
        payer,
        payer_keypair,
        definition,
        payer_asset,
        sink_asset,
    }
}

struct TransferFeeFixture {
    state: State,
    payer: AccountId,
    payer_keypair: KeyPair,
    recipient: AccountId,
    fee_definition: AssetDefinitionId,
    payer_transfer: AssetId,
    recipient_transfer: AssetId,
    payer_fee: AssetId,
}

enum TransferFeeMode {
    Balance(Option<Quantity>),
    SameAsset,
    Sequence,
    InvalidFeeAsset,
}

impl TransferFeeFixture {
    fn accepted_transfer(
        &self,
        chain_id: &ChainId,
        fee_payment: dm_transaction::FeePaymentIntent,
        message: &str,
    ) -> AcceptedTransaction<'static> {
        accept_test_transaction_with_message(
            &self.state,
            chain_id,
            signed_transfer_transaction(
                chain_id,
                &self.payer,
                fee_payment,
                &self.payer_transfer,
                self.recipient.clone(),
                &self.payer_keypair,
            ),
            message,
        )
    }

    fn validate_transfer<'state>(
        &'state self,
        chain_id: &ChainId,
        latest: &SignedBlock,
        fee_payment: dm_transaction::FeePaymentIntent,
    ) -> (crate::state::StateBlock<'state>, ValidBlock) {
        validate_signed_test_transaction(
            &self.state,
            chain_id,
            latest,
            self.payer_keypair.private_key(),
            signed_transfer_transaction(
                chain_id,
                &self.payer,
                fee_payment,
                &self.payer_transfer,
                self.recipient.clone(),
                &self.payer_keypair,
            ),
        )
    }

    fn assert_balances(
        &self,
        state_block: &crate::state::StateBlock<'_>,
        payer_transfer: u32,
        recipient_transfer: u32,
        payer_fee: u32,
    ) {
        let assets = state_block.world.assets();
        assert_eq!(
            assets.get(&self.payer_transfer).expect("payer rose").0,
            Quantity::from(payer_transfer)
        );
        assert_eq!(
            assets
                .get(&self.recipient_transfer)
                .expect("recipient rose")
                .0,
            Quantity::from(recipient_transfer)
        );
        assert_eq!(
            assets.get(&self.payer_fee).expect("payer xor").0,
            Quantity::from(payer_fee)
        );
    }
}

fn transfer_fee_fixture(chain_id: &ChainId, mode: TransferFeeMode) -> TransferFeeFixture {
    let (payer_id, payer_keypair) = gen_account_in("wonderland");
    let (recipient_id, _) = gen_account_in("wonderland");
    let (sink_id, _) = gen_account_in("wonderland");
    let domain_id = DomainId::try_new("wonderland", "universal").unwrap();
    let transfer_asset_definition_id =
        AssetDefinitionId::new(domain_id.clone(), "rose".parse().expect("asset name"));
    let fee_asset_definition_id =
        AssetDefinitionId::new(domain_id.clone(), "xor".parse().expect("asset name"));
    let payer_transfer_asset = AssetId::of(transfer_asset_definition_id.clone(), payer_id.clone());
    let recipient_transfer_asset =
        AssetId::of(transfer_asset_definition_id.clone(), recipient_id.clone());
    let default_payer_fee_asset = AssetId::of(fee_asset_definition_id.clone(), payer_id.clone());
    let (
        include_fee_definition,
        payer_fee_balance,
        require_sequence,
        configured_fee_asset,
        transfer_balance,
        payer_fee_asset,
        fixture_fee_definition,
    ) = match mode {
        TransferFeeMode::Balance(balance) => (
            true,
            balance,
            false,
            fee_asset_definition_id.to_string(),
            Quantity::from(5_u32),
            default_payer_fee_asset,
            fee_asset_definition_id.clone(),
        ),
        TransferFeeMode::SameAsset => (
            false,
            None,
            false,
            transfer_asset_definition_id.to_string(),
            Quantity::from(1_u32),
            payer_transfer_asset.clone(),
            transfer_asset_definition_id.clone(),
        ),
        TransferFeeMode::Sequence => (
            true,
            Some(Quantity::from(10_u32)),
            true,
            fee_asset_definition_id.to_string(),
            Quantity::from(5_u32),
            default_payer_fee_asset,
            fee_asset_definition_id.clone(),
        ),
        TransferFeeMode::InvalidFeeAsset => (
            false,
            None,
            false,
            "not-an-asset-literal".to_owned(),
            Quantity::from(5_u32),
            default_payer_fee_asset,
            fee_asset_definition_id.clone(),
        ),
    };
    let mut definitions = vec![
        AssetDefinition::numeric(transfer_asset_definition_id)
            .with_name("rose".to_owned())
            .build(&payer_id),
    ];
    let mut assets = vec![
        Asset::new(payer_transfer_asset.clone(), transfer_balance),
        Asset::new(recipient_transfer_asset.clone(), Quantity::zero()),
    ];
    if include_fee_definition {
        definitions.push(
            AssetDefinition::numeric(fee_asset_definition_id.clone())
                .with_name("xor".to_owned())
                .build(&payer_id),
        );
    }
    if let Some(balance) = payer_fee_balance {
        assets.push(Asset::new(payer_fee_asset.clone(), balance));
    }
    let mut world = test_world_with_assets(
        vec![Domain::new(domain_id).build(&payer_id)],
        vec![
            Account::new(payer_id.clone()).build(&payer_id),
            Account::new(recipient_id.clone()).build(&recipient_id),
            Account::new(sink_id.clone()).build(&sink_id),
        ],
        definitions,
        assets,
        Vec::new(),
    );
    if require_sequence {
        let mut parameters = iroha_data_model::parameter::system::Parameters::default();
        parameters.transaction = parameters.transaction.with_ingress_enforcement(false, true);
        world.parameters = mv::cell::Cell::new(parameters);
        world.tx_sequences.insert(payer_id.clone(), 5);
    }
    let mut state = state_with_test_lane_manifests(world, chain_id);
    configure_test_nexus_fees(&mut state, true, configured_fee_asset, &sink_id);
    TransferFeeFixture {
        state,
        payer: payer_id,
        payer_keypair,
        recipient: recipient_id,
        fee_definition: fixture_fee_definition,
        payer_transfer: payer_transfer_asset,
        recipient_transfer: recipient_transfer_asset,
        payer_fee: payer_fee_asset,
    }
}

#[tokio::test]
async fn validate_and_record_transactions_allows_missing_authority_self_register() {
    let chain_id = ChainId::from("missing-authority-self-register-block");

    let (authority, keypair) = gen_account_in("wonderland");
    let world = World::new();
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new_with_chain(world, kura, query_handle, chain_id.clone());
    install_test_lane_manifests(&state);
    let (max_clock_drift, tx_limits) = {
        let state_view = state.world.view();
        let params = state_view.parameters();
        (params.sumeragi().max_clock_drift(), params.transaction())
    };

    let tx = TransactionBuilder::new(
        chain_id.clone(),
        authority.clone(),
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([
        InstructionBox::from(Register::account(Account::new(authority.clone()))),
        InstructionBox::from(Log::new(Level::INFO, "self-register".into())),
    ])
    .sign(keypair.private_key());
    let crypto_cfg = state.crypto();
    let tx = AcceptedTransaction::accept(
        tx,
        &chain_id,
        max_clock_drift,
        tx_limits,
        crypto_cfg.as_ref(),
    )
    .expect("admission should accept transaction shape");

    let unverified_block = BlockBuilder::new(vec![tx])
        .chain(0, state.view().latest_block().as_deref())
        .sign(keypair.private_key())
        .unpack(|_| {});

    let mut state_block = state.block(unverified_block.header);
    let valid_block = unverified_block
        .validate_and_record_transactions(&mut state_block)
        .unpack(|_| {});

    assert!(
        valid_block.as_ref().errors().next().is_none(),
        "self-register block path should not produce transaction errors"
    );
    assert!(
        state_block.world.accounts.get(&authority).is_some(),
        "authority account should be materialized during block execution"
    );
}
