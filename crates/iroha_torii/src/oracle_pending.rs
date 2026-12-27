//! Provider-only, exact-slot discovery of pending Soracles observations.
//! The caller can learn who reported for each request, never their observations.

use std::{net::SocketAddr, num::NonZeroU64};

use axum::{
    Extension,
    extract::{ConnectInfo, Path, RawQuery, State},
    http::HeaderMap,
    response::IntoResponse as _,
};
use iroha_core::{
    oracle::{ObservationWindow, ObservationWindowKey},
    state::WorldReadOnly,
};
use iroha_crypto::Hash;
use iroha_data_model::oracle::{FeedConfig, FeedConfigVersion, FeedId, FeedSlot, OracleId};
use mv::storage::StorageReadOnly;
use norito::json::{BoundedJsonError, JsonSerialize, JsonWriteSink, Value};

use crate::{
    AxResponse, Error, JsonBody, SharedAppState, acquire_query_admission,
    app_auth::VerifiedCanonicalRequest, check_access,
};

// Bound the whole response, including the case of many different request hashes.
// Refuse a partial answer rather than silently omitting a provider's own observation.
const MAX_WINDOWS: usize = 64;
const MAX_PROVIDER_ROWS: usize = 1024;

// This release has no selected clock authority. Both the metadata and the protected
// observation read stay closed until Core can attest the clock on the same snapshot.
// A feed name, cadence or client-supplied time is insufficient.
fn selected_slot_duration_ms(
    _world: &impl WorldReadOnly,
    _feed: &FeedConfig,
) -> Option<NonZeroU64> {
    None
}

#[derive(Debug, PartialEq, Eq, JsonSerialize)]
struct PendingWindow {
    feed_config_version: FeedConfigVersion,
    slot: FeedSlot,
    request_hash: Hash,
    providers: Vec<OracleId>,
}

fn invalid_slot() -> Error {
    Error::AppQueryValidation {
        code: "invalid_oracle_slot",
        message: "expected one active slot in canonical unsigned decimal".to_owned(),
    }
}

fn slot_query(query: Option<&str>) -> Result<FeedSlot, Error> {
    let raw = query
        .and_then(|s| s.strip_prefix("slot="))
        .ok_or_else(invalid_slot)?;
    raw.parse::<FeedSlot>()
        .ok()
        .filter(|slot| slot.to_string() == raw)
        .ok_or_else(invalid_slot)
}

fn unavailable() -> Error {
    Error::AppServiceUnavailable {
        code: "oracle_pending_unavailable",
        message: "a complete bounded set of pending observations is unavailable".to_owned(),
    }
}

fn provider_feed<'a>(
    requested: &FeedId,
    feed: Option<&'a FeedConfig>,
    caller: &OracleId,
    selected: impl FnOnce(&FeedConfig) -> Option<NonZeroU64>,
) -> Result<&'a FeedConfig, Error> {
    let Some(feed) = feed.filter(|feed| {
        feed.feed_id == *requested && feed.providers.contains(caller) && selected(feed).is_some()
    }) else {
        return Err(Error::AppForbidden {
            code: "oracle_provider_required",
            message: "pending observations require membership in the selected feed".to_owned(),
        });
    };
    Ok(feed)
}

pub(super) async fn handler(
    State(app): State<SharedAppState>,
    Extension(verified): Extension<VerifiedCanonicalRequest>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(raw_id): Path<String>,
    RawQuery(query): RawQuery,
) -> Result<AxResponse, Error> {
    check_access(
        &app,
        &headers,
        Some(remote.ip()),
        "v1/soracles/feeds/pending",
    )
    .await?;
    let id = raw_id
        .parse::<FeedId>()
        .map_err(|_| Error::AppQueryValidation {
            code: "invalid_oracle_feed",
            message: "invalid Soracles feed identifier".to_owned(),
        })?;
    let slot = slot_query(query.as_deref())?;
    let _permit = acquire_query_admission(&app, false).await?;
    let view = app.state.query_view();
    let world = view.world();
    let feed = provider_feed(
        &id,
        world.oracle_feeds().get(&id),
        &verified.account,
        |feed| selected_slot_duration_ms(world, feed),
    )?;
    let latest = world
        .oracle_history()
        .get(&id)
        .and_then(|records| records.iter().map(|record| record.event.slot).max());
    let rows = pending_windows(world.oracle_observations(), feed, slot, latest)?;
    Ok(JsonBody(rows).into_response())
}

fn pending_windows(
    store: &impl StorageReadOnly<ObservationWindowKey, ObservationWindow>,
    feed: &FeedConfig,
    slot: FeedSlot,
    latest: Option<FeedSlot>,
) -> Result<Vec<PendingWindow>, Error> {
    if !feed.is_active_slot(slot) {
        return Err(invalid_slot());
    }
    // Every recorded outcome closes its slot and all earlier ones, across versions.
    if latest.is_some_and(|closed| slot <= closed) {
        return Ok(Vec::new());
    }
    let key = |byte| {
        ObservationWindowKey::new(
            feed.feed_id.clone(),
            feed.feed_config_version,
            slot,
            Hash::prehashed([byte; Hash::LENGTH]),
        )
    };
    let mut rows = Vec::new();
    let mut remaining = MAX_PROVIDER_ROWS;
    for (key, window) in store.range(key(0)..=key(u8::MAX)) {
        let count = window.observations.len();
        if rows.len() == MAX_WINDOWS
            || count == 0
            || count > remaining
            || count > usize::from(feed.max_observers)
            || window.slot != slot
            || window.feed_config_version != feed.feed_config_version
            || window.request_hash != key.request_hash
        {
            return Err(unavailable());
        }
        for (provider, observation) in &window.observations {
            let body = &observation.body;
            if !feed.providers.contains(provider)
                || body.provider_id != *provider
                || body.feed_id != feed.feed_id
                || body.feed_config_version != feed.feed_config_version
                || body.slot != slot
                || body.request_hash != key.request_hash
            {
                return Err(unavailable());
            }
        }
        remaining -= count;
        rows.push(PendingWindow {
            feed_config_version: key.feed_config_version,
            slot,
            request_hash: key.request_hash,
            providers: window.observations.keys().cloned().collect(),
        });
    }
    Ok(rows)
}

/// Add clock metadata only to the JSON projection of a selected feed. Legacy entries
/// retain their own serializer, including in a mixed list. No change to the ledger type.
enum FeedRow {
    Legacy(FeedConfig),
    Timed(Value),
}

impl JsonSerialize for FeedRow {
    fn json_serialize(&self, out: &mut String) {
        match self {
            Self::Legacy(feed) => feed.json_serialize(out),
            Self::Timed(value) => value.json_serialize(out),
        }
    }

    fn json_serialize_to(&self, out: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        match self {
            Self::Legacy(feed) => feed.json_serialize_to(out),
            Self::Timed(value) => value.json_serialize_to(out),
        }
    }
}

fn feed_row(feed: &FeedConfig, duration: Option<NonZeroU64>) -> Result<FeedRow, Error> {
    let Some(duration) = duration else {
        return Ok(FeedRow::Legacy(feed.clone()));
    };
    let mut value = norito::json::to_value(feed).map_err(|_| unavailable())?;
    let fields = value.as_object_mut().ok_or_else(unavailable)?;
    if fields
        .insert("slot_duration_ms".into(), Value::from(duration.get()))
        .is_some()
    {
        return Err(unavailable());
    }
    Ok(FeedRow::Timed(value))
}

pub(super) fn feed_list(world: &impl WorldReadOnly) -> Result<AxResponse, Error> {
    let feeds = world
        .oracle_feeds()
        .iter()
        .map(|(_, feed)| feed_row(feed, selected_slot_duration_ms(world, feed)))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(JsonBody(feeds).into_response())
}

#[cfg(test)]
mod tests;
