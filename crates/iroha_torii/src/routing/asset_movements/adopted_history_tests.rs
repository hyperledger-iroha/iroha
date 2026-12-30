//! Asset movements of the original Taira network after its cut.
//!
//! Heights of the fixture: 1 to 3 are archived, block 5 holds the one transfer, 6 is the tip.

use super::*;
use crate::{collections::specs, routing::collection_sources::collection_limits};
use iroha_core::sumeragi::certified_chain::AdoptedTairaStore;
use iroha_torii_shared::list_query::{FilterExpr, field};

fn app(store: &AdoptedTairaStore) -> crate::SharedAppState {
    let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
    let unique = Arc::get_mut(&mut app).expect("unique fixture app");
    unique.state = Arc::clone(store.state());
    unique.kura = Arc::clone(store.kura());
    app
}

/// The question of a wallet backend that follows one asset with
/// `POST /v1/assets/{definition_id}/movements/query` and a `block_height` filter.
#[tokio::test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
async fn movements_after_the_cut_are_found_by_block_height() {
    let (store, history) = AdoptedTairaStore::with_history();
    let app = app(&store);
    let feed: &'static MovementFeed = Box::leak(Box::new(MovementFeed::new(MAX_ROWS)));
    assert!(
        feed.ensure_current(&app).await.is_ok(),
        "one read folds every block that this release can read"
    );
    assert_eq!(feed.read().height, 6);
    assert_eq!(
        feed.read().not_retained_below,
        0,
        "the archived heights are no rows that this node dropped"
    );
    let scope = history.definition.to_string();
    let select = |filter: Option<FilterExpr>| {
        let mut query = ListQuery::new().limit(10);
        if let Some(filter) = filter {
            query = query.filter(filter);
        }
        let prepared = collections::prepare(
            &specs::ASSET_MOVEMENTS,
            &scope,
            &query,
            &collection_limits(),
        )
        .expect("valid movement query");
        let page = feed
            .page(
                app.state.as_ref(),
                &prepared,
                &history.definition,
                &DataspaceReadVisibility::all_for_tests(),
            )
            .expect("a current index answers");
        assert_eq!(page.next_cursor, None, "the page ends normally");
        page.items
    };
    let height = || field("block_height");
    for filter in [
        None,
        Some(height().gt(3_u64)),
        Some(height().gte(1_u64)),
        Some(height().eq(5_u64)),
    ] {
        let rows = select(filter);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row["kind"].as_str(), Some("TRANSFER"));
        assert_eq!(row["amount"].as_str(), Some("7"));
        assert_eq!(row["block_height"].as_u64(), Some(5));
        assert_eq!(
            row["tx_hash"].as_str(),
            Some(history.transfer.to_string().as_str())
        );
        assert_eq!(
            row["from_account_id"].as_str(),
            Some(history.sender.to_string().as_str())
        );
        assert_eq!(
            row["to_account_id"].as_str(),
            Some(history.recipient.to_string().as_str())
        );
    }
    for filter in [height().gt(5_u64), height().lt(4_u64)] {
        assert!(select(Some(filter)).is_empty());
    }
}

/// A replaced chain folds again from the first readable block, never from an archived one.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_replaced_chain_folds_again_from_the_first_block_after_the_cut() {
    let (store, _) = AdoptedTairaStore::with_history();
    let app = app(&store);
    let feed = MovementFeed::new(MAX_ROWS);
    assert_eq!(feed.position(&app.state), (3, true));
    {
        let mut index = feed.write();
        index.height = 6;
        index.tip = Some(store.hash(5));
    }
    assert_eq!(feed.position(&app.state), (6, false));
    feed.fold_to_tip(&app, true);
    assert_eq!(feed.position(&app.state), (6, true));
    assert_eq!(feed.read().rows, 1);
}
