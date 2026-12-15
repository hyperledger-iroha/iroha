//! Eight independent four-bin orders sharing one sponsor and the same two committees.
//! Setup completes before sealing. Every order takes its authority context from the
//! same committed block, after the last book registration.

use super::*;

pub(super) const BATCH_SIZE: usize = 8;
const LEGS: usize = 2;

pub(super) struct Case {
    pub(super) legs: Vec<GovernedLeg>,
    pub(super) market: Market,
    pub(super) pool_tx: SignedTransaction,
    pub(super) pool_height: u64,
    pub(super) terms: AtomicPrivateSettlementV1,
    pub(super) intent: PricedSettlementIntentV1,
}

/// The caller registers the first pair to advance both routes past activation.
/// The extra assets use that same signed domain and ordinary global balance policy.
fn additional_assets() -> Vec<InstructionBox> {
    (LEGS..BATCH_SIZE * LEGS)
        .map(|ordinal| {
            Register::asset_definition(AssetDefinition::numeric(
                cbdc_asset_definition_id(ordinal),
                format!("CBDC {}", ordinal + 1),
                AssetBalancePolicy::Global,
                Some(settlement_domain_id()),
            ))
            .into()
        })
        .collect()
}

fn orders(
    network_id: NetworkId,
    routes: &[PrivateSettlementRouteV1],
    activation: u64,
    expiry: u64,
) -> Result<Vec<(Vec<GovernedLeg>, Market)>> {
    ensure!(
        routes.len() == LEGS
            && routes[0].dataspace_id != routes[1].dataspace_id
            && routes[0].lane_id != routes[1].lane_id,
        "priced batch requires two separate routes"
    );
    ensure!(
        activation < expiry && expiry < u64::MAX,
        "invalid setup window"
    );
    let mut books = BTreeSet::new();
    let mut pools = BTreeSet::new();
    let mut policies = BTreeSet::new();
    let mut assets = BTreeSet::new();
    let mut traders = BTreeSet::new();
    let mut orders = Vec::with_capacity(BATCH_SIZE);
    for case in 0..BATCH_SIZE {
        let definitions = [0, 1].map(|i| cbdc_asset_definition_id(case * LEGS + i));
        let pool_ids = [0, 1].map(|_| PrivacyPoolIdV1::new(rand::random()));
        let mut legs = governed_legs_for_pools(
            routes,
            activation,
            expiry,
            Some(&definitions),
            Some(&pool_ids),
        )?;
        for (i, leg) in legs.iter_mut().enumerate() {
            // Assign each revision-one policy its own identity before deriving
            // the governance digest, private funding notes or payment statements.
            let mut policy = leg.policy.body.clone();
            policy.policy_id = Hash::new(&norito::encode_canonical(&pool_ids[i])?);
            leg.policy = PrivateSettlementAuditPolicyV1::new(policy)?;
            leg.governance = PrivateSettlementPoolGovernanceV1::from_restricted_mapping(
                leg.route,
                pool_ids[i],
                definitions[i].clone(),
                leg.governance.body.asset_binding_salt,
                &leg.policy,
                leg.governance.body.lifecycle,
            )?;
            ensure!(
                pools.insert(leg.governance.body.pool_id)
                    && assets.insert(leg.governance.body.asset_definition_id.clone())
                    && policies.insert(leg.policy.body.policy_id),
                "duplicate pool, asset or audit policy"
            );
        }
        let direction = if case % 2 == 0 {
            SwapDirectionV1::BaseIn
        } else {
            SwapDirectionV1::QuoteIn
        };
        let mut market = market(network_id, &legs, expiry, direction)?;
        ensure!(books.insert(market.term.pool_id), "duplicate book");
        let trader = KeyPair::random_with_algorithm(Algorithm::Ed25519);
        ensure!(
            trader.public_key() != ALICE_KEYPAIR.public_key()
                && traders.insert(trader.public_key().clone()),
            "duplicate trader or trader is the provider"
        );
        market.payments[usize::from(market.term.paying_ordinal)].payer = trader.clone();
        market.payments[usize::from(market.term.delivering_ordinal)].recipient = trader;
        for (i, payment) in market.payments.iter_mut().enumerate() {
            payment.memo = format!("BCK26-priced-{case}-{i}").into_bytes();
        }
        orders.push((legs, market));
    }
    Ok(orders)
}

pub(super) fn funded(
    network: &Network,
    sponsor: &Client,
    routes: &[PrivateSettlementRouteV1],
    observers: &[Client],
) -> Result<Vec<Case>> {
    ensure!(observers.len() == BATCH_SIZE);
    let id = network.network_id();
    let account = sponsor.account_client();
    ensure!(
        account.authority() == &*ALICE_ID,
        "unexpected batch sponsor"
    );
    let opening = sponsor_nexus_fee_balance(sponsor)?;
    let assets = additional_assets();
    let setup_fees = u32::try_from(assets.len() + (LEGS + 1) * BATCH_SIZE)?;
    let draft = iroha::client::AccountTransactionDraft::new(
        assets,
        bounded_nexus_fee(),
        Metadata::default(),
    );
    let tx = account.sign_transaction(account.prepare_transaction(draft)?)?;
    sponsor
        .submit_transaction_and_wait(&tx)
        .wrap_err("register batch currencies")?;

    let activation = require_genesis_private_note_profile(sponsor)?;
    let expiry = activation
        .checked_add(1000)
        .ok_or_else(|| eyre!("expiry overflow"))?;
    let orders = orders(id, routes, activation, expiry)?;
    let mut funding = Vec::new();
    for (legs, market) in &orders {
        funding.push(governed_pool_activation_instructions(
            id,
            legs,
            &market.payments,
        )?);
    }
    for leg in 0..LEGS {
        batch::apply_wave(
            sponsor,
            observers,
            funding.iter().map(|items| items[leg].clone().into()),
        )
        .wrap_err_with(|| format!("activate batch leg {leg}"))?;
    }
    let books = batch::apply_wave(
        sponsor,
        observers,
        orders
            .iter()
            .map(|(_, market)| market.registration.clone().into()),
    )
    .wrap_err("register independent DLMM books")?;
    let prepared = orders
        .into_iter()
        .zip(books)
        .map(|((legs, market), (tx, h))| (legs, market, tx, h))
        .collect::<Vec<_>>();
    let ready = converged_ledger(network, sponsor, 0)?;
    let height = ready.height;
    ensure!(
        prepared
            .iter()
            .all(|(_, _, _, h)| activation < *h && *h <= height),
        "unapplied setup transaction"
    );
    ensure_exact_private_settlement_carrier_fees(
        &opening,
        &sponsor_nexus_fee_balance(sponsor)?,
        setup_fees,
        "priced batch setup",
    )?;

    let mut bundles = BTreeSet::new();
    let mut cases = Vec::with_capacity(BATCH_SIZE);
    for (legs, market, pool_tx, pool_height) in prepared {
        validate_pool_activation_context(&legs, height, expiry)?;
        let terms = proof_manifest(id, height, expiry, &legs)?;
        let intent = priced_intent(&terms, market.term.clone())?;
        intent.validate_against_config(&market.registration.config)?;
        ensure!(bundles.insert(intent.bundle_id), "duplicate priced bundle");
        cases.push(Case {
            legs,
            market,
            pool_tx,
            pool_height,
            terms,
            intent,
        });
    }
    Ok(cases)
}

#[test]
fn batch_seals_eight_disjoint_orders_in_both_directions() -> Result<()> {
    use iroha::data_model::isi::RegisterBox;
    let id =
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"priced batch")));
    let routes = measurement_routes_v1(LEGS)?;
    let mut assets = participant_asset_registrations(TopologyShape::new(LEGS));
    assets.extend(additional_assets());
    ensure!(assets.len() == BATCH_SIZE * LEGS);
    let orders = orders(id, &routes, 10, 100)?;
    ensure!(orders.len() == BATCH_SIZE);
    let mut inputs = BTreeSet::new();
    let mut nullifiers = BTreeSet::new();
    let mut outputs = BTreeSet::new();
    let mut recipients = BTreeSet::new();
    let mut bundles = BTreeSet::new();
    for (case, (legs, market)) in orders.iter().enumerate() {
        let pay = usize::from(market.term.paying_ordinal);
        let deliver = usize::from(market.term.delivering_ordinal);
        ensure!(pay == case % 2 && deliver == 1 - pay);
        ensure!(
            market.payments[pay].payer.public_key()
                == market.payments[deliver].recipient.public_key()
        );
        ensure!(market.payments[pay].recipient.public_key() == ALICE_KEYPAIR.public_key());
        ensure!(market.payments[deliver].payer.public_key() == ALICE_KEYPAIR.public_key());
        let terms = proof_manifest(id, 50, 100, legs)?;
        let intent = priced_intent(&terms, market.term.clone())?;
        intent.validate_against_config(&market.registration.config)?;
        ensure!(bundles.insert(intent.bundle_id));
        for (i, leg) in legs.iter().enumerate() {
            let Some(RegisterBox::AssetDefinition(asset)) = assets[case * LEGS + i]
                .as_any()
                .downcast_ref::<RegisterBox>()
            else {
                return Err(eyre!("missing currency registration"));
            };
            ensure!(asset.object.id == leg.governance.body.asset_definition_id);
            ensure!(asset.object.owning_domain.as_ref() == Some(&settlement_domain_id()));
            let sealed = seal_payment(
                i,
                leg,
                &terms,
                hash(0x55 + i as u8),
                &market.payments[i],
                Some((&intent, market.payee_secret)),
                &mut rand::rng(),
                &mut rand::rng(),
            )?;
            ensure!(inputs.insert(sealed.plaintext.inputs[0].commitment));
            nullifiers.extend(sealed.statement.nullifiers);
            outputs.extend(sealed.statement.output_commitments);
            recipients.extend(
                sealed
                    .statement
                    .encrypted_outputs
                    .iter()
                    .map(|row| row.recipient),
            );
        }
    }
    ensure!(inputs.len() == 16 && nullifiers.len() == 32);
    ensure!(outputs.len() == 48 && recipients.len() == 48);
    Ok(())
}

#[test]
fn batch_rejects_missing_or_repeated_routes_and_invalid_windows() -> Result<()> {
    let id =
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"invalid batch")));
    let routes = measurement_routes_v1(LEGS)?;
    ensure!(orders(id, &routes[..1], 10, 100).is_err());
    ensure!(orders(id, &[routes[0]; LEGS], 10, 100).is_err());
    ensure!(orders(id, &routes, 10, 10).is_err());
    ensure!(orders(id, &routes, 10, u64::MAX).is_err());
    Ok(())
}
