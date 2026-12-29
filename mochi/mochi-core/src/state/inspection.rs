//! Signed identity and history reads for the desktop inspectors.
//!
//! History coordinates locate a canonical block. Only the block's matching input and
//! execution output supply the transaction's contents and result.

use crate::{FetchedBlock, fetch_block};
use iroha::{
    client::AccountClient,
    collections::{Collection, ListQuery, Page, field},
};
use iroha_crypto::Hash;
use iroha_data_model::{account::AccountId, block::SignedBlock};
use norito::json::Value;
use std::num::NonZeroU64;

/// Scope of a newest-first history page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Every visible transaction.
    All,
    /// Transactions signed by or referring to this account.
    Account(String),
    /// Transactions referring to this exact balance, including its scope.
    Asset(String),
    /// Transactions referring to any balance of this definition.
    Definition(String),
    /// A single canonical entrypoint hash.
    Transaction(String),
}

impl Scope {
    fn history_query(&self) -> Result<(Collection, ListQuery), String> {
        let query = ListQuery::new().limit(30);
        let transactions = Collection::Transactions;
        Ok(match self {
            Self::All => (transactions, query),
            Self::Account(id) => (
                Collection::AccountTransactions(
                    AccountId::parse_encoded(id).map_err(|e| e.to_string())?,
                ),
                query,
            ),
            Self::Asset(id) => (
                transactions,
                query.filter(field("asset_ids").eq(id.as_str())),
            ),
            Self::Definition(id) => (
                transactions,
                query.filter(field("asset_definition_ids").eq(id.as_str())),
            ),
            Self::Transaction(hash) => {
                let hash = hash
                    .parse::<Hash>()
                    .map_err(|_| "Enter a complete transaction hash.".to_owned())?;
                (
                    transactions,
                    query
                        .filter(field("entrypoint_hash").eq(hash.to_string()))
                        .limit(1),
                )
            }
        })
    }
}

/// One history row from the current validator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryRow {
    /// Exact entrypoint hash.
    pub hash: String,
    /// Committed height.
    pub height: NonZeroU64,
    /// Zero-based position of the network input, independent of its output position.
    pub index: usize,
    /// Block identity when the validator provides it.
    pub block_hash: Option<String>,
    /// Signer, when applicable.
    pub authority: Option<String>,
    /// Original signed transaction time, when provided.
    pub timestamp_ms: Option<u64>,
    /// Execution status as reported in the history projection.
    pub applied: Option<bool>,
}

impl HistoryRow {
    fn parse(row: &Value) -> Result<Self, String> {
        let text = |key| row.get(key).and_then(Value::as_str).map(str::to_owned);
        let number = |key| row.get(key).and_then(Value::as_u64);
        let malformed = || "The validator returned invalid transaction coordinates.".to_owned();
        Ok(Self {
            hash: text("entrypoint_hash")
                .filter(|hash| hash.parse::<Hash>().is_ok())
                .ok_or_else(malformed)?,
            height: number("block_height")
                .and_then(NonZeroU64::new)
                .ok_or_else(malformed)?,
            index: number("block_index")
                .and_then(|i| usize::try_from(i).ok())
                .ok_or_else(malformed)?,
            block_hash: text("block_hash"),
            authority: text("authority"),
            timestamp_ms: number("timestamp_ms"),
            applied: row.get("result_ok").and_then(Value::as_bool),
        })
    }

    fn check_block(&self, block: &SignedBlock) -> Result<(), String> {
        if block.header().height() != self.height
            || self
                .block_hash
                .as_ref()
                .is_some_and(|hash| hash != &block.hash().to_string())
            || block
                .network_entrypoints()
                .nth(self.index)
                .is_none_or(|input| input.hash().to_string() != self.hash)
        {
            return Err(
                "The block does not match this history row. Refresh the history and try again."
                    .into(),
            );
        }
        Ok(())
    }

    /// Read this exact input, even when the row lies beyond the hash lookup's scan budget.
    ///
    /// # Errors
    /// Returns a block transport error or a mismatch with this history record.
    pub async fn fetch(&self, reader: &AccountClient) -> Result<(FetchedBlock, usize), String> {
        let fetched = fetch_block(reader, self.height)
            .await
            .map_err(|e| e.to_string())?;
        self.check_block(&fetched.block)?;
        Ok((fetched, self.index))
    }
}

/// A bounded page. Even an empty page can have a continuation.
#[derive(Debug, Default)]
pub struct HistoryPage {
    /// Newest entries first.
    pub rows: Vec<HistoryRow>,
    /// Opaque continuation for this query.
    pub next: Option<String>,
}

/// Fetch one page of account, asset, definition or network history.
///
/// # Errors
/// Returns a validation, transport, cursor or decoding error.
pub async fn history(
    reader: &AccountClient,
    scope: &Scope,
    cursor: Option<&str>,
    address_discriminant: u16,
) -> Result<HistoryPage, String> {
    // Parse the I105 literal on the selected network. Never carry its thread-local
    // rendering profile across an await.
    let request = {
        let _profile =
            iroha_data_model::account::address::ChainDiscriminantGuard::enter(address_discriminant);
        scope.history_query()?
    };
    history_page(reader, request, cursor).await
}

async fn history_page(
    reader: &AccountClient,
    (collection, mut query): (Collection, ListQuery),
    cursor: Option<&str>,
) -> Result<HistoryPage, String> {
    if let Some(cursor) = cursor {
        query = query.cursor(cursor);
    }
    let page = reader
        .list_page(
            &collection,
            &query.select([
                "entrypoint_hash",
                "block_height",
                "block_index",
                "block_hash",
                "authority",
                "timestamp_ms",
                "result_ok",
            ]),
        )
        .await
        .map_err(|e| e.to_string())?;
    if cursor.is_some() && page.next_cursor.as_deref() == cursor {
        return Err("The transaction history cursor did not advance.".into());
    }
    Ok(HistoryPage {
        rows: page
            .items
            .iter()
            .map(HistoryRow::parse)
            .collect::<Result<_, _>>()?,
        next: page.next_cursor,
    })
}

/// Look up a submitted hash and read its canonical block, without submitting anything.
///
/// # Errors
/// The hash is invalid, missing in the scanned history or inconsistent with the streamed block.
pub async fn transaction(
    reader: &AccountClient,
    hash: &str,
) -> Result<(FetchedBlock, usize), String> {
    let scope = Scope::Transaction(hash.to_owned());
    let mut cursor = None;
    for _ in 0..8 {
        let page = history_page(reader, scope.history_query()?, cursor.as_deref()).await?;
        if let Some(row) = page.rows.first() {
            if !row.hash.eq_ignore_ascii_case(hash) {
                return Err("The validator returned a different transaction.".into());
            }
            return row.fetch(reader).await;
        }
        cursor = page.next;
        if cursor.is_none() {
            return Err(
                "No committed transaction with this hash is visible yet. Refresh to check again."
                    .into(),
            );
        }
    }
    Err(
        "The lookup reached its page limit. Use the transaction history to inspect older blocks."
            .into(),
    )
}

/// Current identity and one page of associated balances, separate from historical results.
#[derive(Debug, Default)]
pub struct Identity {
    /// Exact visible record. Deleted or invisible records can still have history.
    pub record: Option<Value>,
    /// More candidate records remain beyond the current scan budget.
    pub record_next: Option<String>,
    /// Balances held by the account or associated with a definition.
    pub balances: Vec<Value>,
    /// Opaque continuation for the next page of balances.
    pub next: Option<String>,
}

// Explorer applies a predicate *after* reading a source page. A filtered page can
// therefore be empty even when a later page contains the exact requested ID.
async fn matching_page(
    reader: &AccountClient,
    collection: &Collection,
    key: &str,
    id: &str,
    cursor: Option<&str>,
) -> Result<Page<Value>, String> {
    let mut query = ListQuery::new().filter(field(key).eq(id)).limit(100);
    if let Some(cursor) = cursor {
        query = query.cursor(cursor);
    }
    let mut remaining = 8;
    loop {
        remaining -= 1;
        let page = reader
            .list_page(collection, &query)
            .await
            .map_err(|e| e.to_string())?;
        if page.next_cursor.is_some() && page.next_cursor == query.cursor {
            return Err("The record cursor did not advance.".into());
        }
        if page
            .items
            .iter()
            .any(|row| row.get(key).and_then(Value::as_str) != Some(id))
        {
            return Err("The validator returned a different record.".into());
        }
        if page.items.is_empty()
            && remaining > 0
            && let Some(next) = query.next_page(&page)
        {
            query = next;
        } else {
            return Ok(page);
        }
    }
}

/// Read the requested record directly instead of searching a partial dashboard.
///
/// # Errors
/// Refuses a mismatched record, stale cursor or failed collection read.
pub async fn identity(
    reader: &AccountClient,
    scope: &Scope,
    record_cursor: Option<&str>,
    balance_cursor: Option<&str>,
) -> Result<Identity, String> {
    let (id, collection, balance_field) = match scope {
        Scope::Account(id) => (id, Collection::Accounts, Some("account_id")),
        Scope::Definition(id) => (
            id,
            Collection::ExplorerAssetDefinitions,
            Some("definition_id"),
        ),
        Scope::Asset(id) => (id, Collection::ExplorerAssets, None),
        Scope::All | Scope::Transaction(_) => return Ok(Identity::default()),
    };
    let page = matching_page(reader, &collection, "id", id, record_cursor).await?;
    let record = page.items.into_iter().next();
    let mut result = Identity {
        record_next: if record.is_none() {
            page.next_cursor
        } else {
            None
        },
        record,
        ..Identity::default()
    };
    if let Some(key) = balance_field {
        let page =
            matching_page(reader, &Collection::ExplorerAssets, key, id, balance_cursor).await?;
        result.balances = page.items;
        result.next = page.next_cursor;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block_detail::sample_block;

    #[test]
    fn history_scopes_bind_one_exact_identity() {
        let account = iroha_test_samples::ALICE_ID.to_string();
        let (collection, _) = Scope::Account(account).history_query().unwrap();
        assert!(matches!(collection, Collection::AccountTransactions(_)));
        let (_, asset) = Scope::Asset("x#y#dataspace:3".into())
            .history_query()
            .unwrap();
        let (_, definition) = Scope::Definition("x".into()).history_query().unwrap();
        assert_eq!(asset.filter, Some(field("asset_ids").eq("x#y#dataspace:3")));
        assert_eq!(
            definition.filter,
            Some(field("asset_definition_ids").eq("x"))
        );
        assert!(
            Scope::Transaction("incomplete".into())
                .history_query()
                .is_err()
        );
        assert!(Scope::All.history_query().unwrap().1.filter.is_none());
    }

    #[test]
    fn history_coordinates_are_checked_against_the_canonical_block() {
        let block = sample_block(Ok(Default::default()), vec![]);
        let hash = block
            .network_entrypoints()
            .next()
            .unwrap()
            .hash()
            .to_string();
        let mut row = HistoryRow::parse(&norito::json!({
            "entrypoint_hash":hash, "block_height":1, "block_index":0, "result_ok":true
        }))
        .unwrap();
        assert_eq!(row.applied, Some(true));
        row.check_block(&block).unwrap();
        row.index = 1;
        assert!(row.check_block(&block).is_err());
        row.index = 0;
        row.block_hash = Some("another block".into());
        assert!(row.check_block(&block).is_err());
        assert!(HistoryRow::parse(&norito::json!({"block_height":0})).is_err());
    }
}
