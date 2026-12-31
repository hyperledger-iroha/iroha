//! Public readback of published media from this node's own custody.
//!
//! Responses carry signed evidence and committed shards. A viewer checks both, so
//! it can use any operator, and combine shards from several, without trusting one.

use std::{collections::BTreeMap, io, time::Duration};

use axum::{
    body::{Body, Bytes},
    extract::{ConnectInfo, Path as AxumPath, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::Response,
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{da::manifest::DaManifestV1, taikai::TaikaiStreamBindingV1};
use iroha_torii_shared::{
    ErrorEnvelope,
    da::taikai::{TAIKAI_FRAGMENT_PAGE_MAX, TaikaiFragmentPageV1},
};
use norito::{derive::NoritoDeserialize, json::JsonDeserialize};

use super::super::{floors, source};
use super::published;
use crate::{AppState, Error, NoritoQuery, SharedAppState, panic_recovery, utils};

/// The part of a stream that one page request asks for.
#[derive(Debug, Clone, JsonDeserialize, NoritoDeserialize, norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii::da::taikai::FragmentPageQuery")]
pub struct FragmentPageQuery {
    /// First DA sequence to return. The default is the oldest retained fragment.
    pub from: Option<u64>,
    /// Most fragments to return, up to 64.
    pub limit: Option<u32>,
}

type Failure = (StatusCode, String);

fn failure(status: StatusCode, message: &str) -> Failure {
    (status, message.to_owned())
}

fn storage(error: io::Error) -> Failure {
    match error.kind() {
        io::ErrorKind::NotFound => failure(
            StatusCode::NOT_FOUND,
            "this operator does not retain the requested Taikai media",
        ),
        _ => (
            StatusCode::SERVICE_UNAVAILABLE,
            format!("cannot read retained Taikai media: {error}"),
        ),
    }
}

fn parse_stream(text: &str) -> Result<TaikaiStreamBindingV1, Failure> {
    let invalid = || {
        failure(
            StatusCode::BAD_REQUEST,
            "the stream must be the 64-digit hexadecimal hash of its opening transaction",
        )
    };
    let mut bytes = [0; 32];
    hex::decode_to_slice(text, &mut bytes).map_err(|_| invalid())?;
    let stream = TaikaiStreamBindingV1::new(HashOf::from_untyped_unchecked(Hash::prehashed(bytes)));
    if stream.transaction_hash.as_ref() != bytes.as_slice() {
        return Err(invalid());
    }
    Ok(stream)
}

/// The first retained and the last consumed DA sequence of a stream.
fn retained_range(
    app: &AppState,
    stream: &TaikaiStreamBindingV1,
) -> io::Result<Option<(u64, u64)>> {
    let mut range: Option<(u64, u64)> = None;
    for (window, head) in app.da_receipt_log.epoch_windows(stream.epoch()) {
        let first = floors::load(&app.da_ingest.manifest_store_dir, window)?
            .map_or(0, |floor| floor.sequence);
        range = Some(range.map_or((first, head), |(low, high)| {
            (low.min(first), high.max(head))
        }));
    }
    Ok(range)
}

fn read_page(
    app: &AppState,
    stream: &TaikaiStreamBindingV1,
    query: &FragmentPageQuery,
) -> Result<TaikaiFragmentPageV1, Failure> {
    published::page(
        &app.da_ingest.manifest_store_dir,
        stream.transaction_hash.as_ref(),
        retained_range(app, stream).map_err(storage)?,
        query.from.unwrap_or(0),
        query.limit.unwrap_or(TAIKAI_FRAGMENT_PAGE_MAX),
    )
    .map_err(storage)
}

fn read_shard(
    app: &AppState,
    stream: &TaikaiStreamBindingV1,
    sequence: u64,
    index: u32,
) -> Result<Vec<u8>, Failure> {
    let spool = &app.da_ingest.manifest_store_dir;
    let fragment = published::load(spool, stream.transaction_hash.as_ref(), sequence)
        .map_err(storage)?
        .ok_or_else(|| {
            failure(
                StatusCode::NOT_FOUND,
                "this operator has not published a fragment at this DA sequence",
            )
        })?;
    let manifest = DaManifestV1::decode_canonical(&fragment.manifest)
        .map_err(|error| storage(io::Error::other(error.to_string())))?;
    source::read_shard(spool, &manifest, index).map_err(|error| match error.kind() {
        io::ErrorKind::InvalidInput => (StatusCode::BAD_REQUEST, error.to_string()),
        // A viewer that hears about an outage waits. This shard will not come back, so it
        // must look for another one at once.
        io::ErrorKind::InvalidData => {
            iroha_logger::error!(
                stream = %stream.transaction_hash,
                sequence,
                index,
                %error,
                "a retained Taikai shard is damaged; viewers recover it from other shards"
            );
            failure(
                StatusCode::NOT_FOUND,
                "this operator's copy of the shard is damaged",
            )
        }
        _ => storage(error),
    })
}

/// The identity that the rate limits use: an authenticated token or the remote address.
fn caller(
    app: &AppState,
    headers: &HeaderMap,
    remote: std::net::SocketAddr,
) -> Result<String, Error> {
    let principal = crate::validate_api_token(app, headers)?.authenticated_principal();
    Ok(one_network(crate::rate_limit_key(
        headers,
        Some(remote.ip()),
        "v1/taikai/streams",
        principal,
    )))
}

/// An IPv6 host usually owns a whole /64, so all its addresses count as one caller.
fn one_network(caller: String) -> String {
    match caller.parse::<std::net::Ipv6Addr>() {
        Ok(address) if address.to_ipv4_mapped().is_none() => {
            let network = u128::from(address) >> 64 << 64;
            format!("{}/64", std::net::Ipv6Addr::from(network))
        }
        _ => caller,
    }
}

/// Admit a bounded public read and run it on a blocking worker.
async fn read<T: Send + 'static>(
    app: SharedAppState,
    headers: &HeaderMap,
    remote: std::net::SocketAddr,
    job: impl FnOnce(&AppState) -> Result<T, Failure> + Send + 'static,
) -> Result<Result<T, Response>, Error> {
    crate::check_access(&app, headers, Some(remote.ip()), "v1/taikai/streams").await?;
    if app.kura.emergency_fast_startup_enabled() {
        return Ok(Err(refuse(failure(
            StatusCode::SERVICE_UNAVAILABLE,
            "Taikai media is unavailable during emergency Fast startup",
        ))));
    }
    let admission = crate::acquire_query_admission(&app, false).await?;
    let (result, _admission) =
        panic_recovery::join_recoverable(panic_recovery::spawn_blocking_recoverable(move || {
            (job(&app), admission)
        }))
        .await
        .map_err(|error| Error::AppServiceUnavailable {
            code: "taikai_readback_worker_failed",
            message: error.to_string(),
        })?;
    Ok(result.map_err(refuse))
}

fn refuse((status, message): Failure) -> Response {
    let code = match status {
        StatusCode::BAD_REQUEST => "bad_request",
        StatusCode::NOT_FOUND => "not_found",
        StatusCode::TOO_MANY_REQUESTS => "too_many_requests",
        _ => "service_unavailable",
    };
    utils::respond_with_status_and_format(
        status,
        &ErrorEnvelope::new(code, message),
        utils::ResponseFormat::Json,
    )
}

/// Memory for answers that viewers are still reading. Slow readers can use up this share,
/// but neither the query capacity nor the memory of the node.
static UNSENT: Unsent = Unsent::new(256 << 20);
/// Even a viewer on a slow line reads the largest answer in this time.
const READING_TIME: Duration = Duration::from_mins(2);
/// Answers go out in parts of this size, so that a reader who is too slow can be stopped.
const PART_BYTES: usize = 64 << 10;

/// Bytes of unfinished answers, in total and for each caller.
struct Unsent {
    limit: usize,
    used: parking_lot::Mutex<(usize, BTreeMap<String, usize>)>,
}

impl Unsent {
    const fn new(limit: usize) -> Self {
        Self {
            limit,
            used: parking_lot::Mutex::new((0, BTreeMap::new())),
        }
    }

    /// One caller gets an eighth of the memory, so that it cannot stop the others.
    fn reserve(&'static self, caller: String, bytes: usize) -> Result<Reading, Failure> {
        let mut used = self.used.lock();
        let (total, callers) = &mut *used;
        let own = callers.get(&caller).copied().unwrap_or(0);
        if bytes > (self.limit / 8).saturating_sub(own) {
            return Err(failure(
                StatusCode::TOO_MANY_REQUESTS,
                "this address has too many unfinished answers; read them before the next request",
            ));
        }
        if bytes > self.limit.saturating_sub(*total) {
            return Err(failure(
                StatusCode::SERVICE_UNAVAILABLE,
                "too many viewers are reading from this operator; use another one or retry later",
            ));
        }
        *total += bytes;
        callers.insert(caller.clone(), own + bytes);
        Ok(Reading {
            pool: self,
            caller,
            bytes,
        })
    }
}

/// The memory of one answer. It is returned when the viewer has read the answer, takes too
/// long, or goes away.
struct Reading {
    pool: &'static Unsent,
    caller: String,
    bytes: usize,
}

impl Drop for Reading {
    fn drop(&mut self) {
        let mut used = self.pool.used.lock();
        let (total, callers) = &mut *used;
        *total = total.saturating_sub(self.bytes);
        if let Some(own) = callers.get_mut(&self.caller) {
            *own = own.saturating_sub(self.bytes);
            if *own == 0 {
                callers.remove(&self.caller);
            }
        }
    }
}

/// Send `body` in parts until it is complete or `time` has passed.
///
/// The connection asks for the next part once it has room. A reader who takes a few bytes at
/// a time would otherwise keep the memory for as long as it likes.
fn parts(
    body: Vec<u8>,
    reading: Reading,
    time: Duration,
) -> impl futures::Stream<Item = io::Result<Bytes>> {
    let started = tokio::time::Instant::now();
    futures::stream::unfold(
        (Bytes::from(body), reading),
        move |(mut left, reading)| async move {
            if left.is_empty() {
                return None;
            }
            if started.elapsed() > time {
                let slow = io::Error::new(io::ErrorKind::TimedOut, "the viewer reads too slowly");
                return Some((Err(slow), (Bytes::new(), reading)));
            }
            let part = left.split_to(left.len().min(PART_BYTES));
            Some((Ok(part), (left, reading)))
        },
    )
}

fn respond(
    caller: String,
    body: Vec<u8>,
    content_type: &'static str,
    cache: &'static str,
) -> Response {
    let reading = match UNSENT.reserve(caller, body.len()) {
        Ok(reading) => reading,
        Err(refusal) => return refuse(refusal),
    };
    let length = body.len();
    let mut response = Response::new(Body::from_stream(parts(body, reading, READING_TIME)));
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

/// `GET /v1/taikai/streams/{transaction}/fragments`
pub async fn handler_get_taikai_fragments(
    State(app): State<SharedAppState>,
    AxumPath(transaction): AxumPath<String>,
    NoritoQuery(query): NoritoQuery<FragmentPageQuery>,
    headers: HeaderMap,
    ConnectInfo(remote): ConnectInfo<std::net::SocketAddr>,
) -> Result<Response, Error> {
    let caller = caller(&app, &headers, remote)?;
    let page = read(app, &headers, remote, move |app| {
        let page = read_page(app, &parse_stream(&transaction)?, &query)?;
        norito::encode_canonical(&page).map_err(|error| storage(io::Error::other(error)))
    })
    .await?;
    // A later publication or expiry changes the page.
    Ok(page.map_or_else(
        |refusal| refusal,
        |bytes| respond(caller, bytes, utils::NORITO_MIME_TYPE, "no-store"),
    ))
}

/// `GET /v1/taikai/streams/{transaction}/fragments/{sequence}/shards/{index}`
pub async fn handler_get_taikai_shard(
    State(app): State<SharedAppState>,
    AxumPath((transaction, sequence, index)): AxumPath<(String, u64, u32)>,
    headers: HeaderMap,
    ConnectInfo(remote): ConnectInfo<std::net::SocketAddr>,
) -> Result<Response, Error> {
    let caller = caller(&app, &headers, remote)?;
    let shard = read(app, &headers, remote, move |app| {
        read_shard(app, &parse_stream(&transaction)?, sequence, index)
    })
    .await?;
    // The signed manifest fixes these bytes for the life of the stream.
    Ok(shard.map_or_else(
        |refusal| refusal,
        |bytes| {
            respond(
                caller,
                bytes,
                "application/octet-stream",
                "public, max-age=3600, immutable",
            )
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_identifiers_are_exact_transaction_hashes() {
        let hash = Hash::new(b"opening");
        let stream = parse_stream(&hash.to_string()).unwrap();
        assert_eq!(stream.transaction_hash.as_ref(), hash.as_ref());
        for text in ["", "00", &"z".repeat(64), &hash.to_string()[1..]] {
            assert_eq!(parse_stream(text).unwrap_err().0, StatusCode::BAD_REQUEST);
        }
    }

    #[test]
    fn one_caller_cannot_use_the_memory_of_the_others() {
        static POOL: Unsent = Unsent::new(800);
        let full = |caller: &str, bytes| {
            let refusal = POOL.reserve(caller.to_owned(), bytes);
            refusal.err().map(|(status, _)| status)
        };
        let slow = [60, 40].map(|bytes| POOL.reserve("slow".into(), bytes).unwrap());
        assert_eq!(full("slow", 1), Some(StatusCode::TOO_MANY_REQUESTS));
        let others: Vec<_> = (0..7)
            .map(|i| POOL.reserve(format!("viewer {i}"), 100).unwrap())
            .collect();
        assert_eq!(full("late", 1), Some(StatusCode::SERVICE_UNAVAILABLE));
        drop(slow);
        assert_eq!(full("late", 100), None);
        assert_eq!(full("slow", 100), None);
        drop(others);
        let used = POOL.used.lock();
        assert_eq!((used.0, used.1.len()), (0, 0));
    }

    #[tokio::test]
    async fn an_answer_occupies_its_memory_until_the_viewer_has_read_it() {
        let own = || UNSENT.used.lock().1.get("reader").copied();
        let body: Vec<u8> = (0..=255).cycle().take(150_000).collect();
        let answer = respond(
            "reader".into(),
            body.clone(),
            "application/octet-stream",
            "no-store",
        );
        assert_eq!(answer.headers()[header::CONTENT_LENGTH], "150000");
        assert_eq!(own(), Some(150_000));
        let read = axum::body::to_bytes(answer.into_body(), 150_000).await;
        assert_eq!(read.unwrap(), body);
        assert_eq!(own(), None);

        drop(respond("reader".into(), body, "text/plain", "no-store"));
        assert_eq!(own(), None, "a viewer that goes away returns its memory");
    }

    #[tokio::test(start_paused = true)]
    async fn a_viewer_that_reads_too_slowly_loses_its_connection() {
        use futures::StreamExt as _;
        static POOL: Unsent = Unsent::new(1 << 23);
        let reading = POOL.reserve("slow".into(), 200_000).unwrap();
        let mut answer = Box::pin(parts(vec![1; 200_000], reading, READING_TIME));
        for wait in [Duration::ZERO, READING_TIME] {
            tokio::time::advance(wait).await;
            assert_eq!(answer.next().await.unwrap().unwrap().len(), PART_BYTES);
        }
        tokio::time::advance(Duration::from_millis(1)).await;
        let error = answer.next().await.unwrap().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(answer.next().await.is_none());
        assert_eq!(POOL.used.lock().0, 0);
    }

    #[test]
    fn the_addresses_of_one_ipv6_network_share_their_memory() {
        let key = |caller: &str| one_network(caller.to_owned());
        assert_eq!(key("2001:db8:1:2::7"), "2001:db8:1:2::/64");
        assert_eq!(key("2001:db8:1:2:ffff::1"), key("2001:db8:1:2::7"));
        assert_ne!(key("2001:db8:1:3::7"), key("2001:db8:1:2::7"));
        for other in ["203.0.113.7", "::ffff:203.0.113.7", "token:abc"] {
            assert_eq!(key(other), other);
        }
    }

    #[test]
    fn missing_media_is_not_reported_as_an_outage() {
        assert_eq!(
            storage(io::ErrorKind::NotFound.into()).0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            storage(io::ErrorKind::InvalidData.into()).0,
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
}
