// What an account reads about escrows, checked against what execution then accepts.

const MARKETPLACE_ACTIONS: [account_reads::AssetEscrowActionV1; 6] = {
    use account_reads::AssetEscrowActionV1 as Action;
    [
        Action::Accept,
        Action::MarkPaymentSent,
        Action::Release,
        Action::Cancel,
        Action::OpenDispute,
        Action::ResolveDispute,
    ]
};

fn run_marketplace_action(
    tx: &mut StateTransaction<'_, '_>,
    escrow_id: EscrowId,
    action: account_reads::AssetEscrowActionV1,
    account: &AccountId,
) -> Result<(), Error> {
    use account_reads::AssetEscrowActionV1 as Action;
    match action {
        Action::Accept => AcceptAssetEscrow { escrow_id }.execute(account, tx),
        Action::MarkPaymentSent => MarkEscrowPaymentSent { escrow_id }.execute(account, tx),
        Action::Release => ReleaseAssetEscrow { escrow_id }.execute(account, tx),
        Action::Cancel => CancelAssetEscrow { escrow_id }.execute(account, tx),
        Action::OpenDispute => OpenEscrowDispute {
            escrow_id,
            evidence_hashes: Vec::new(),
        }
        .execute(account, tx),
        Action::ResolveDispute => ResolveEscrowDispute {
            escrow_id,
            buyer_amount: Quantity::from(30_u32),
            seller_amount: Quantity::from(10_u32),
            evidence_hashes: Vec::new(),
        }
        .execute(account, tx),
    }
}

#[test]
fn listed_escrow_actions_are_exactly_the_ones_that_execute() {
    use account_reads::AssetEscrowActionV1 as Action;

    let [seller, buyer, court, stranger] =
        ["read-seller", "read-buyer", "read-court", "read-stranger"].map(fixture_account);
    let asset = fixture_asset_definition_id();
    let state = state_with_parties(&seller, &buyer, &court, &asset, Quantity::from(100_u32));
    let mut block = state.block(block_header(&state, 1_000));
    let id = fixture_escrow_id("account-reads");
    // Every status that a marketplace escrow can reach, by the steps that lead to it.
    let paths: [&[(Action, &AccountId)]; 7] = [
        &[],
        &[(Action::Cancel, &seller)],
        &[(Action::Accept, &buyer)],
        &[(Action::Accept, &buyer), (Action::MarkPaymentSent, &buyer)],
        &[(Action::Accept, &buyer), (Action::OpenDispute, &seller)],
        &[
            (Action::Accept, &buyer),
            (Action::MarkPaymentSent, &buyer),
            (Action::Release, &seller),
        ],
        &[
            (Action::Accept, &buyer),
            (Action::OpenDispute, &buyer),
            (Action::ResolveDispute, &court),
        ],
    ];
    let mut accepted = 0;
    for path in paths {
        for account in [&seller, &buyer, &court, &stranger] {
            for action in MARKETPLACE_ACTIONS {
                let mut tx =
                    block.transaction_for_fastpq_testing(Hash::new(b"escrow-account-reads"));
                grant_court_permission(&mut tx, &court);
                let stored = tx.world.accounts.get(&court).expect("court").clone();
                tx.world.accounts.insert(stranger.clone(), stored);
                OpenAssetEscrow {
                    escrow_id: id,
                    asset_definition: asset.clone(),
                    amount: Quantity::from(40_u32),
                    evidence_hashes: Vec::new(),
                }
                .execute(&seller, &mut tx)
                .expect("open");
                for (step, signer) in path {
                    run_marketplace_action(&mut tx, id, *step, signer).expect("path step");
                }
                let record = tx.world.asset_escrows.get(&id).expect("record").clone();
                let listed = account_reads::escrow_actions(
                    &tx.world,
                    &record,
                    account,
                    account_reads::may_resolve_disputes(&tx.world, account),
                )
                .contains(&action);
                let executed = run_marketplace_action(&mut tx, id, action, account);
                assert_eq!(
                    listed,
                    executed.is_ok(),
                    "{:?} by {account} in {:?}: {executed:?}",
                    action,
                    record.status
                );
                accepted += usize::from(listed);
            }
        }
    }
    // Open: 3 accept, 1 cancel. Accepted: 4. Payment sent: 3. Disputed: 1.
    assert_eq!(accepted, 12);
}

#[test]
fn an_account_reads_its_own_escrows_and_the_court_reads_disputes() {
    use account_reads::{escrows_in_status, may_read_escrow, party_escrows};

    let [seller, buyer, court, stranger] =
        ["page-seller", "page-buyer", "page-court", "page-stranger"].map(fixture_account);
    let asset = fixture_asset_definition_id();
    let state = state_with_parties(&seller, &buyer, &court, &asset, Quantity::from(1_u32));
    let mut block = state.block(block_header(&state, 1_000));
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"escrow-account-pages"));
    grant_court_permission(&mut tx, &court);
    let statuses = [
        AssetEscrowStatus::Open,
        AssetEscrowStatus::Accepted,
        AssetEscrowStatus::Disputed,
        AssetEscrowStatus::Disputed,
        AssetEscrowStatus::Resolved,
    ];
    let mut rows = Vec::new();
    for (index, status) in statuses.into_iter().enumerate() {
        // The two parties change sides, so a page must merge both indexes.
        let (sells, buys) = if index % 2 == 0 {
            (&seller, &buyer)
        } else {
            (&buyer, &seller)
        };
        let record = asset_escrow_fixture(
            fixture_escrow_id(&format!("page-{index}")),
            sells.clone(),
            (status != AssetEscrowStatus::Open).then(|| buys.clone()),
            asset.clone(),
            status,
        );
        tx.world
            .insert_asset_escrow_entry(&record)
            .expect("insert escrow");
        rows.push(record);
    }
    rows.sort_by_key(|record| record.id);
    let world = &tx.world;

    let own: Vec<_> = rows
        .iter()
        .filter(|row| row.seller == seller || row.buyer.as_ref() == Some(&seller))
        .map(|row| row.id)
        .collect();
    assert_eq!(own.len(), 5);
    for limit in 1..=6 {
        let mut read = Vec::new();
        let mut after = None;
        loop {
            let page = party_escrows(world, &seller, after.as_ref(), limit);
            assert!(page.records.len() <= limit);
            read.extend(page.records.iter().map(|record| record.id));
            after = page.records.last().map(|record| record.id);
            if !page.has_more {
                break;
            }
        }
        assert_eq!(read, own, "pages of {limit}");
    }
    assert_eq!(party_escrows(world, &buyer, None, 10).records.len(), 4);
    for outsider in [&court, &stranger] {
        assert!(party_escrows(world, outsider, None, 10).records.is_empty());
    }

    let docket = escrows_in_status(world, AssetEscrowStatus::Disputed, None, 1);
    assert_eq!((docket.records.len(), docket.has_more), (1, true));
    let rest = escrows_in_status(
        world,
        AssetEscrowStatus::Disputed,
        Some(&docket.records[0].id),
        1,
    );
    assert_eq!((rest.records.len(), rest.has_more), (1, false));

    for row in &rows {
        let readable = [&seller, &court, &stranger].map(|who| may_read_escrow(world, row, who));
        let expected = match row.status {
            AssetEscrowStatus::Open => [true, true, true],
            AssetEscrowStatus::Disputed | AssetEscrowStatus::Resolved => [true, true, false],
            _ => [true, false, false],
        };
        assert_eq!(readable, expected, "{:?}", row.status);
    }
}
