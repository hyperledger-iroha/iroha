//! Read a paid stream from its storage operators.
//!
//! An operator supplies signed evidence and shards. Neither is trusted: the pinned
//! publisher signs every fragment, and its manifest commits to every shard. The viewer
//! can therefore combine shards from several operators and drop one that is slow,
//! incomplete or wrong.

use super::{
    ParsedArgs,
    hls::Slot,
    live::{Assembler, Key, LiveDirectory, Ready},
    playback::{self, Options, Timeline},
    publish_staged_outputs, unix_ms, write_output_bytes,
};
use futures::{StreamExt as _, stream::FuturesUnordered};
use iroha_data_model::{
    da::manifest::{ChunkCommitment, ChunkRole, DaManifestV1},
    taikai::{TaikaiEventId, TaikaiSegmentEnvelopeV1, TaikaiStreamId, TaikaiTrackKind},
};
use iroha_torii_shared::da::taikai::{
    TAIKAI_FRAGMENT_PAGE_MAX, TAIKAI_FRAGMENT_PAGE_MAX_BYTES, TaikaiFragmentPageV1,
    TaikaiFragmentV1,
};
use norito::json::{self, Map, Value};
use reqwest::{StatusCode, Url};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    num::NonZeroUsize,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};
use tokio::{
    sync::{Semaphore, mpsc},
    task::{AbortHandle, JoinSet},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Slots in the live window unless `--live-window` says otherwise.
const DEFAULT_WINDOW: usize = 6;
/// Fragments that are fetched at the same time, and requests for one of them. Together they
/// bound the connections, and a slow link still completes each shard in time.
const MAX_FRAGMENTS: usize = 4;
const MAX_SHARDS: usize = 6;
/// Requests for one fragment including late ones that were already replaced.
const MAX_REQUESTS: usize = MAX_SHARDS * 2;
/// The shortest wait before another operator or parity helps out with a late shard.
const PATIENCE: Duration = Duration::from_secs(1);
/// What a missing and a wrong or failed answer add to an operator's cost.
const ABSENT: Duration = Duration::from_millis(250);
const BROKEN: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// After this time without an answer to a listing, nobody knows whether the stream goes on.
const LATE_PAGE: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(250);
/// Fragments on the first page of a listing, and how quickly a page has to arrive before the
/// next one is larger. A slow link gets small pages before a request can time out.
const FIRST_PAGE: u32 = 8;
const QUICK_PAGE: Duration = Duration::from_secs(2);
/// Pause after a page with fragments. No operator can keep the viewer busy with listings.
const PAGE_PAUSE: Duration = Duration::from_millis(50);
const MAX_BACKOFF: Duration = Duration::from_secs(5);
/// Wait for the remaining operators after the first one has shown its live edge.
const START_GRACE: Duration = Duration::from_secs(1);
/// Fragment numbers of a stream that counts as just begun. More of them show every rendition.
const NEW_STREAM: u64 = 2;
/// Shortest wait for a late rendition. A player buffers several fragments, so one such wait
/// does not interrupt playback.
const HOLD: Duration = Duration::from_secs(2);
/// Failed requests in a row after which a recording goes on without an operator.
const LOST_AFTER: u32 = 5;
/// A recording stops listing after this time without progress at any operator.
const QUIET: Duration = Duration::from_secs(15);
/// What a fragment that another operator has already listed adds to that time.
const PER_COPY: Duration = Duration::from_millis(100);
/// How long an operator that does not answer is waited for, by a recording and at the end of
/// a live stream.
const OUTAGE: Duration = Duration::from_secs(300);
/// The shortest time between two notices that an operator fails.
const NOTICE_PAUSE: Duration = Duration::from_secs(60);

/// Remote playback settings from the command line.
#[derive(Default)]
pub(super) struct Remote {
    pub(super) operators: Vec<Url>,
    /// Save everything that is retained now instead of following the live edge.
    pub(super) recording: bool,
    /// Record everything, and mark what no operator can supply as a gap.
    pub(super) allow_gaps: bool,
    /// Finish the playlists after this time without a new fragment.
    pub(super) exit_after_idle: Option<Duration>,
}

impl Remote {
    pub(super) fn add_operator(&mut self, text: &str) -> Result<()> {
        let mut url = Url::parse(text)?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(
                "--operator requires a plain HTTP(S) Torii URL without credentials or query".into(),
            );
        }
        if !url.path().ends_with('/') {
            let path = format!("{}/", url.path());
            url.set_path(&path);
        }
        if self.operators.contains(&url) {
            return Err("duplicate --operator".into());
        }
        self.operators.push(url);
        Ok(())
    }
}

#[derive(Clone, Copy, Default)]
struct Health {
    /// What a shard from this operator has cost lately, if it was ever asked for one. This
    /// includes the penalties for useless answers and selects the operator.
    cost: Option<Duration>,
    /// How long its useful answers took lately. This tells how fast the link is.
    pace: Option<Duration>,
    /// When it was asked for what it did not answer, if it has not answered since.
    down_since: Option<Instant>,
    /// When it answered again after its latest outage.
    back_at: Option<Instant>,
    /// When it was last asked for a shard during a long outage.
    probed: Option<Instant>,
}

struct Operator {
    base: Url,
    health: Mutex<Health>,
}

impl Operator {
    fn health(&self) -> std::sync::MutexGuard<'_, Health> {
        self.health.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Operators with a low cost are asked first, so one that was never asked gets its turn.
    fn cost(&self) -> Duration {
        self.health().cost.unwrap_or_default()
    }

    fn charge(&self, elapsed: Duration, outcome: &Outcome) {
        let blend = |average: Option<Duration>, new| {
            Some(average.map_or(new, |average| (average * 4 + new) / 5))
        };
        let mut health = self.health();
        match outcome {
            Outcome::Useful => {
                health.cost = blend(health.cost, elapsed);
                health.pace = blend(health.pace, elapsed);
            }
            Outcome::Useless(penalty) => health.cost = blend(health.cost, elapsed + *penalty),
        }
    }

    /// It did not answer a request that was sent at `asked`.
    fn failed(&self, asked: Instant) {
        self.health().down_since.get_or_insert(asked);
    }

    fn answered(&self) {
        let mut health = self.health();
        if health.down_since.take().is_some() {
            health.back_at = Some(Instant::now());
        }
    }

    /// Whether to ask this operator for a shard now. After a long outage one request from time
    /// to time finds out whether it is back, and the others do not wait for it.
    fn is_worth_asking(&self) -> bool {
        let mut health = self.health();
        if health
            .down_since
            .is_none_or(|since| since.elapsed() < OUTAGE)
        {
            return true;
        }
        let due = health.probed.is_none_or(|at| at.elapsed() >= MAX_BACKOFF);
        if due {
            health.probed = Some(Instant::now());
        }
        due
    }

    fn name(&self) -> &str {
        self.base.as_str().trim_end_matches('/')
    }
}

/// Charges an operator for one shard request when the request ends, also if the viewer
/// stopped waiting for it. An operator that never answers therefore loses its place.
struct Attempt<'a> {
    operator: &'a Operator,
    started: Instant,
    outcome: Outcome,
}

enum Outcome {
    Useful,
    /// No usable shard, and what this adds to the cost of the operator.
    Useless(Duration),
}

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        self.operator.charge(self.started.elapsed(), &self.outcome);
    }
}

/// Torii explains every refusal in JSON.
fn is_json(response: &reqwest::Response) -> bool {
    response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|kind| kind.to_str().ok())
        .is_some_and(|kind| kind.starts_with("application/json"))
}

enum Failure {
    /// The operator answered that it does not hold the data.
    Absent,
    /// The operator answered with something that was not asked for.
    Wrong(String),
    /// No usable answer. A later request may succeed.
    Broken(String),
}

/// Why no operator supplied a shard.
enum Miss {
    /// Every operator that listed the fragment has lost the shard.
    Lost,
    /// At least one of them did not answer.
    Unanswered,
}

/// Why a fragment could not be assembled.
#[derive(Debug)]
enum Shortage {
    /// The operators answered, but no longer hold enough of its shards.
    Lost,
    /// An operator that may hold more of them did not answer.
    Unanswered,
    Invalid(String),
}

impl std::fmt::Display for Shortage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Lost => "its operators no longer hold enough shards of it",
            Self::Unanswered => "an operator does not answer",
            Self::Invalid(reason) => reason,
        })
    }
}

struct Client {
    http: reqwest::Client,
    stream: String,
    operators: Vec<Operator>,
    fragments: Semaphore,
}

/// A fragment whose signature and commitments were checked.
struct Evidence {
    envelope: TaikaiSegmentEnvelopeV1,
    manifest: DaManifestV1,
    init: Vec<u8>,
}

impl Evidence {
    fn key(&self) -> Key {
        (
            self.envelope.segment_sequence,
            self.envelope.rendition_id.to_string(),
        )
    }

    fn span(&self) -> (u64, u64) {
        let start = self.envelope.segment_start_pts.as_micros();
        // Evidence validation has checked this sum.
        let duration = u64::from(self.envelope.segment_duration.as_micros());
        (start, start.saturating_add(duration))
    }
}

/// One fragment and the DA sequence at which each operator listed it. Only these operators
/// are asked for its shards.
struct Located {
    evidence: Evidence,
    places: Mutex<BTreeMap<usize, u64>>,
}

/// The shards of one fragment that are still to be asked for. Data comes first. Every shard
/// that is lost or late is replaced by one parity shard of its stripe. The parity across
/// stripes comes last.
struct Plan<'a> {
    chunks: &'a [ChunkCommitment],
    queue: VecDeque<usize>,
    parity: Vec<usize>,
    held: BTreeMap<u32, Vec<u8>>,
}

impl<'a> Plan<'a> {
    /// `held` are the shards that an earlier attempt has already verified.
    fn new(chunks: &'a [ChunkCommitment], held: BTreeMap<u32, Vec<u8>>) -> Self {
        let (parity, data): (Vec<_>, Vec<_>) = (0..chunks.len())
            .filter(|at| !held.contains_key(&chunks[*at].index))
            .partition(|at| chunks[*at].parity);
        Self {
            chunks,
            queue: data.into(),
            parity,
            held,
        }
    }

    /// Whether some parity covers more than one stripe.
    fn has_parity_across(&self) -> bool {
        self.chunks
            .iter()
            .any(|chunk| matches!(chunk.role, ChunkRole::LocalParity | ChunkRole::StripeParity))
    }

    fn replace(&mut self, lost: usize) {
        let stripe = self.chunks[lost].group_id;
        let same = self.parity.iter().position(|at| {
            let chunk = &self.chunks[*at];
            chunk.role == ChunkRole::GlobalParity && chunk.group_id == stripe
        });
        match same {
            Some(position) => self.queue.push_back(self.parity.remove(position)),
            None if self.has_parity_across() => self.queue.extend(self.parity.drain(..)),
            // The parity of another stripe cannot help.
            None => {}
        }
    }

    /// Whether every stripe has as many shards as it has data.
    fn complete(&self) -> bool {
        let mut lacking = BTreeMap::<u32, i64>::new();
        for chunk in self.chunks {
            let held = self.held.contains_key(&chunk.index);
            match chunk.role {
                ChunkRole::Data => {
                    *lacking.entry(chunk.group_id).or_default() += i64::from(!held);
                }
                ChunkRole::GlobalParity => {
                    *lacking.entry(chunk.group_id).or_default() -= i64::from(held);
                }
                ChunkRole::LocalParity | ChunkRole::StripeParity => {}
            }
        }
        lacking.values().all(|lacking| *lacking <= 0)
    }

    fn has_all_data(&self) -> bool {
        self.chunks
            .iter()
            .all(|chunk| chunk.parity || self.held.contains_key(&chunk.index))
    }
}

/// How the shards of one fragment were obtained.
#[derive(Default)]
struct Supply {
    shards: BTreeMap<usize, u64>,
    recovered: bool,
}

struct Fetched {
    ready: Ready,
    supply: Supply,
    elapsed: Duration,
}

impl Client {
    fn new(remote: &Remote, options: &Options) -> Result<Self> {
        let stream = options.stream.ok_or("--operator needs a pinned stream")?;
        Ok(Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(CONNECT_TIMEOUT)
                .timeout(REQUEST_TIMEOUT)
                // Torii accepts a limited number of connections from one address, which other
                // viewers may share.
                .pool_max_idle_per_host(MAX_REQUESTS)
                .build()?,
            stream: format!("v1/taikai/streams/{}/fragments", stream.transaction_hash),
            operators: remote
                .operators
                .iter()
                .map(|base| Operator {
                    base: base.clone(),
                    health: Mutex::default(),
                })
                .collect(),
            fragments: Semaphore::new(MAX_FRAGMENTS),
        })
    }

    async fn get(
        &self,
        operator: usize,
        path: &str,
        max: usize,
    ) -> std::result::Result<Vec<u8>, Failure> {
        let asked = Instant::now();
        let result = self.request(operator, path, max).await;
        if matches!(result, Err(Failure::Broken(_))) {
            self.operators[operator].failed(asked);
        } else {
            self.operators[operator].answered();
        }
        result
    }

    async fn request(
        &self,
        operator: usize,
        path: &str,
        max: usize,
    ) -> std::result::Result<Vec<u8>, Failure> {
        let broken = |error: reqwest::Error| Failure::Broken(error.without_url().to_string());
        let url = self.operators[operator]
            .base
            .join(path)
            .map_err(|error| Failure::Broken(error.to_string()))?;
        let mut response = self
            .http
            .get(url)
            .header(reqwest::header::ACCEPT_ENCODING, "identity")
            .send()
            .await
            .map_err(broken)?;
        match response.status() {
            StatusCode::OK => {}
            // While the operator is away, a proxy can answer 404 with a page of its own.
            StatusCode::NOT_FOUND if !is_json(&response) => {
                return Err(Failure::Broken(
                    "HTTP 404 that is not from Torii's Taikai service".to_owned(),
                ));
            }
            StatusCode::NOT_FOUND => return Err(Failure::Absent),
            status => return Err(Failure::Broken(format!("HTTP {status}"))),
        }
        let mut body = Vec::new();
        while let Some(part) = response.chunk().await.map_err(broken)? {
            if part.len() > max - body.len() {
                return Err(Failure::Wrong("the response is too large".to_owned()));
            }
            body.extend_from_slice(&part);
        }
        Ok(body)
    }

    async fn page(
        &self,
        operator: usize,
        from: u64,
        limit: u32,
    ) -> std::result::Result<TaikaiFragmentPageV1, String> {
        const MAX: usize = TAIKAI_FRAGMENT_PAGE_MAX_BYTES * 2;
        let path = format!("{}?from={from}&limit={limit}", self.stream);
        let asked = Instant::now();
        let answer = self.get(operator, &path, MAX);
        tokio::pin!(answer);
        let answer = match tokio::time::timeout(LATE_PAGE, &mut answer).await {
            Ok(answer) => answer,
            Err(_) => {
                self.operators[operator].failed(asked);
                answer.await
            }
        };
        let bytes = answer.map_err(|failure| match failure {
            Failure::Absent => "this operator does not serve Taikai streams".to_owned(),
            Failure::Wrong(reason) | Failure::Broken(reason) => reason,
        })?;
        norito::decode_canonical_with_limits(
            &bytes,
            norito::DecodeLimits::new(MAX, MAX, MAX * 2, MAX * 4, 8),
        )
        .map_err(|error| format!("invalid fragment page: {error}"))
        .and_then(|page| {
            in_order(&page, from, limit)
                .then_some(page)
                .ok_or_else(|| "invalid fragment page: fragments out of order".to_owned())
        })
    }

    /// How long an answer may take before it counts as late. On a slow link even the best
    /// operator is slow, and asking twice would only add load. An operator that gave no useful
    /// answer yet says nothing about the link, and an outage does not make it slow. One that is
    /// down counts only if all are.
    fn patience(&self, located: &Located) -> Duration {
        let places = located
            .places
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let best = places
            .keys()
            .filter_map(|operator| {
                let health = *self.operators[*operator].health();
                Some((health.down_since.is_some(), health.pace?))
            })
            .min();
        PATIENCE.max(best.map_or(Duration::ZERO, |(_, pace)| pace) * 3)
    }

    /// Whether it is useless to try this fragment again. `waited` is the time since the first
    /// attempt.
    fn gives_up(&self, located: &Located, waited: Duration) -> bool {
        let places = located
            .places
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        hopeless(
            waited,
            places.keys().map(|operator| {
                let health = *self.operators[*operator].health();
                health.down_since.map(|since| since.elapsed())
            }),
        )
    }

    /// Until when no operator answered, if there was such a time. It ended when the first of
    /// those that answer now came back. One that never failed was always there.
    fn silent_until(&self) -> Option<Instant> {
        self.operators
            .iter()
            .map(|operator| *operator.health())
            .filter(|health| health.down_since.is_none())
            .map(|health| health.back_at)
            .min()
            .unwrap_or_else(|| Some(Instant::now()))
    }

    /// The best operator that lists the fragment and was not asked for this shard yet.
    fn candidate(&self, located: &Located, shard: u32, asked: &[usize]) -> Option<(usize, u64)> {
        let places = located
            .places
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        places
            .iter()
            .filter(|(operator, _)| !asked.contains(operator))
            .min_by_key(|(operator, _)| {
                // Small differences are noise. Equal operators share the shards of a fragment.
                let cost = self.operators[**operator].cost().as_millis() / 50;
                let turn = (**operator + shard as usize) % self.operators.len();
                (cost, turn)
            })
            .map(|(operator, sequence)| (*operator, *sequence))
    }

    async fn ask(
        &self,
        operator: usize,
        sequence: u64,
        chunk: &ChunkCommitment,
    ) -> std::result::Result<(usize, Vec<u8>), Miss> {
        if !self.operators[operator].is_worth_asking() {
            return Err(Miss::Unanswered);
        }
        let mut attempt = Attempt {
            operator: &self.operators[operator],
            started: Instant::now(),
            outcome: Outcome::Useless(Duration::ZERO),
        };
        let path = format!("{}/{sequence}/shards/{}", self.stream, chunk.index);
        let length = chunk.length as usize;
        match self.get(operator, &path, length).await {
            Ok(bytes)
                if bytes.len() == length
                    && blake3::hash(&bytes).as_bytes() == chunk.commitment.as_ref() =>
            {
                attempt.outcome = Outcome::Useful;
                Ok((operator, bytes))
            }
            Err(Failure::Absent) => {
                attempt.outcome = Outcome::Useless(ABSENT);
                Err(Miss::Lost)
            }
            Ok(_) | Err(Failure::Wrong(_)) => {
                attempt.outcome = Outcome::Useless(BROKEN);
                Err(Miss::Lost)
            }
            Err(Failure::Broken(_)) => {
                attempt.outcome = Outcome::Useless(BROKEN);
                Err(Miss::Unanswered)
            }
        }
    }

    /// Fetch one shard. Another operator joins if the answer is absent, wrong or late.
    async fn shard(
        &self,
        located: &Located,
        at: usize,
    ) -> (usize, std::result::Result<(usize, Vec<u8>), Miss>) {
        let chunk = &located.evidence.manifest.chunks[at];
        let mut asked = Vec::new();
        let mut miss = Miss::Lost;
        let mut attempts = FuturesUnordered::new();
        loop {
            if let Some((operator, sequence)) = self.candidate(located, chunk.index, &asked) {
                asked.push(operator);
                attempts.push(self.ask(operator, sequence, chunk));
            }
            if attempts.is_empty() {
                return (at, Err(miss));
            }
            tokio::select! {
                Some(answer) = attempts.next() => match answer {
                    Ok(found) => return (at, Ok(found)),
                    Err(Miss::Unanswered) => miss = Miss::Unanswered,
                    Err(Miss::Lost) => {}
                },
                () = tokio::time::sleep(self.patience(located)) => {}
            }
        }
    }

    /// Assemble one fragment from any sufficient set of its shards. `held` keeps what an
    /// unsuccessful attempt has verified for the next one.
    async fn fragment(
        &self,
        located: &Arc<Located>,
        held: &mut BTreeMap<u32, Vec<u8>>,
    ) -> std::result::Result<Fetched, Shortage> {
        let invalid = |error: &dyn std::fmt::Display| Shortage::Invalid(error.to_string());
        let _turn = self
            .fragments
            .acquire()
            .await
            .map_err(|error| invalid(&error))?;
        let started = Instant::now();
        let mut supply = Supply::default();
        let mut plan = Plan::new(&located.evidence.manifest.chunks, std::mem::take(held));
        let mut running = FuturesUnordered::new();
        // Requests that have no replacement yet.
        let mut open = BTreeSet::new();
        let mut shortage = Shortage::Lost;
        while !plan.complete() {
            while open.len() < MAX_SHARDS
                && running.len() < MAX_REQUESTS
                && let Some(at) = plan.queue.pop_front()
            {
                open.insert(at);
                running.push(self.shard(located, at));
            }
            if running.is_empty() {
                break;
            }
            tokio::select! {
                Some((at, answer)) = running.next() => {
                    let unreplaced = open.remove(&at);
                    match answer {
                        Ok((operator, bytes)) => {
                            *supply.shards.entry(operator).or_default() += 1;
                            plan.held.insert(plan.chunks[at].index, bytes);
                        }
                        Err(miss) => {
                            if matches!(miss, Miss::Unanswered) {
                                shortage = Shortage::Unanswered;
                            }
                            if unreplaced {
                                plan.replace(at);
                            }
                        }
                    }
                }
                () = tokio::time::sleep(self.patience(located)) => {
                    for late in std::mem::take(&mut open) {
                        plan.replace(late);
                    }
                }
            }
        }
        drop(running);
        let complete = plan.complete();
        if !complete {
            *held = plan.held.clone();
            // Only parity across stripes could still fill the hole.
            if !plan.has_parity_across() {
                return Err(shortage);
            }
        }
        supply.recovered = !plan.has_all_data();
        let mut shards = plan.held;
        let source = Arc::clone(located);
        let ready = tokio::task::spawn_blocking(move || assemble(&source.evidence, &mut shards))
            .await
            .map_err(|error| invalid(&error))?
            .map_err(|error| if complete { invalid(&error) } else { shortage })?;
        held.clear();
        Ok(Fetched {
            ready,
            supply,
            elapsed: started.elapsed(),
        })
    }

    /// Fetch a fragment for a recording and wait through an outage of its operators.
    async fn fetch(&self, located: &Arc<Located>) -> std::result::Result<Fetched, Shortage> {
        let started = Instant::now();
        let mut held = BTreeMap::new();
        let mut wait = POLL;
        loop {
            match self.fragment(located, &mut held).await {
                Err(Shortage::Unanswered) if !self.gives_up(located, started.elapsed()) => {
                    tokio::time::sleep(wait).await;
                    wait = (wait * 2).min(MAX_BACKOFF);
                }
                result => return result,
            }
        }
    }
}

/// From when on a stream counts as idle. Time without any answer does not count, but neither a
/// long outage nor an operator that keeps failing holds up the end for more than `OUTAGE`.
fn idle_from(progress: Instant, silent_until: Option<Instant>) -> Instant {
    silent_until.map_or(progress, |at| at.clamp(progress, progress + OUTAGE))
}

/// `outages` holds for each operator how long it has been silent, if it is. The fragments
/// behind the first one do not wait for the same outage again.
fn hopeless(waited: Duration, outages: impl Iterator<Item = Option<Duration>>) -> bool {
    let mut silent = outages.flatten().peekable();
    waited >= OUTAGE || silent.peek().is_some() && silent.all(|outage| outage >= OUTAGE)
}

/// Whether a page moves forward and lists each DA sequence at most once.
fn in_order(page: &TaikaiFragmentPageV1, from: u64, limit: u32) -> bool {
    let mut position = from;
    page.next >= from
        && page.fragments.len() <= limit as usize
        && page.fragments.iter().all(|fragment| {
            let forward = (position..page.next).contains(&fragment.sequence);
            position = fragment.sequence.saturating_add(1);
            forward
        })
}

/// Verify the shards as one payload and pair it with its signed description.
fn assemble(evidence: &Evidence, shards: &mut BTreeMap<u32, Vec<u8>>) -> Result<Ready> {
    let manifest = &evidence.manifest;
    let payload =
        sorafs_car::da_recovery::recover_payload(
            manifest,
            |chunk| Ok(shards.remove(&chunk.index)),
        )?;
    let digest = blake3::hash(&payload);
    if digest.as_bytes() != manifest.blob_hash.as_ref() {
        return Err("the shards do not form the signed Taikai payload".into());
    }
    Ok(Ready {
        track: evidence.envelope.track.clone(),
        init: evidence.init.clone(),
        payload,
        digest,
        signed_unix_ms: evidence.envelope.wallclock_unix_ms,
    })
}

enum Event {
    Fragment {
        operator: usize,
        sequence: u64,
        evidence: Box<Evidence>,
    },
    /// The operator holds this stream up to this DA sequence.
    Head {
        operator: usize,
        head: u64,
    },
    /// The operator has listed everything it had when it was first asked.
    CaughtUp(usize),
    Notice {
        operator: usize,
        message: String,
    },
    /// The operator cannot be read at the moment. Sent for the first failure in a row and
    /// again when the operator seems lost.
    Failing {
        operator: usize,
        message: String,
        lost: bool,
    },
}

fn verify(options: &Options, fragment: &TaikaiFragmentV1) -> Result<Evidence> {
    let envelope = super::decode_envelope(&fragment.envelope)?;
    let manifest = playback::authenticate_bytes(
        &envelope,
        &fragment.manifest,
        &fragment.signing_manifest,
        options.publisher.as_ref().ok_or("missing publisher pin")?,
        options.stream.ok_or("missing stream pin")?,
    )?;
    let init = options.initializer(&envelope)?.into_owned();
    Ok(Evidence {
        envelope,
        manifest,
        init,
    })
}

/// The size of the page after one with `limit` fragments that took `elapsed`, or that failed.
fn next_page(limit: u32, elapsed: Option<Duration>) -> u32 {
    match elapsed {
        Some(elapsed) if elapsed <= QUICK_PAGE => (limit * 2).min(TAIKAI_FRAGMENT_PAGE_MAX),
        Some(elapsed) if elapsed <= QUICK_PAGE * 2 => limit,
        _ => (limit / 2).max(1),
    }
}

/// List one operator's fragments in order until the receiver goes away.
async fn poll(
    client: Arc<Client>,
    options: Arc<Options>,
    operator: usize,
    // DA sequences to look back from the live edge. A recording starts at the oldest.
    lookback: Option<u64>,
    events: mpsc::Sender<Event>,
) {
    let mut from = None;
    let mut head = 0;
    let mut caught_up = false;
    let mut failures = 0_u32;
    let mut backoff = POLL;
    let mut refused = BTreeSet::new();
    // The newest media sequence of each rendition. A page that brings nothing beyond them
    // only costs bandwidth, and each such page makes the next one later.
    let mut newest = BTreeMap::<String, u64>::new();
    let mut dull = POLL;
    // When the last failure was reported, and whether its end is still to be reported.
    let mut told: Option<Instant> = None;
    let mut failing = false;
    let mut limit = FIRST_PAGE;
    loop {
        let asked = Instant::now();
        // No fragment exists at the last sequence number, so this asks for the range alone.
        let result = client
            .page(
                operator,
                from.unwrap_or(u64::MAX),
                from.map_or(1, |_| limit),
            )
            .await;
        let page = match result {
            Ok(page) => page,
            Err(message) => {
                failures = failures.saturating_add(1);
                limit = next_page(limit, None);
                let lost = failures == LOST_AFTER;
                let tell = failures == 1 && told.is_none_or(|at| at.elapsed() >= NOTICE_PAUSE);
                if tell {
                    told = Some(Instant::now());
                    failing = true;
                }
                if tell || lost {
                    let event = Event::Failing {
                        operator,
                        message,
                        lost,
                    };
                    if events.send(event).await.is_err() {
                        return;
                    }
                }
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(MAX_BACKOFF);
                continue;
            }
        };
        backoff = POLL;
        failures = 0;
        if from.is_some() {
            limit = next_page(limit, Some(asked.elapsed()));
        }
        if std::mem::take(&mut failing) {
            let message = "answers again".to_owned();
            if events
                .send(Event::Notice { operator, message })
                .await
                .is_err()
            {
                return;
            }
        }
        let Some(position) = from else {
            head = page.head;
            if events.send(Event::Head { operator, head }).await.is_err() {
                return;
            }
            from = Some(lookback.map_or(page.first_retained, |lookback| {
                page.head.saturating_sub(lookback).max(page.first_retained)
            }));
            continue;
        };
        let empty = page.fragments.is_empty();
        let idle = empty && page.next == position;
        let mut news = false;
        for fragment in page.fragments {
            let event = match verify(&options, &fragment) {
                Ok(evidence) => {
                    let (sequence, rendition) = evidence.key();
                    if newest.get(&rendition).is_none_or(|last| sequence > *last) {
                        newest.insert(rendition, sequence);
                        news = true;
                    }
                    Event::Fragment {
                        operator,
                        sequence: fragment.sequence,
                        evidence: Box::new(evidence),
                    }
                }
                Err(error) => {
                    let message = format!("listed a fragment that is not valid: {error}");
                    // One notice for each distinct reason is enough.
                    if refused.len() >= 16 || !refused.insert(error.to_string()) {
                        continue;
                    }
                    Event::Notice { operator, message }
                }
            };
            if events.send(event).await.is_err() {
                return;
            }
        }
        from = Some(page.next);
        if !caught_up && (idle || page.next >= head) {
            caught_up = true;
            if events.send(Event::CaughtUp(operator)).await.is_err() {
                return;
            }
        }
        let pause = match (news, empty) {
            (true, _) => PAGE_PAUSE,
            (false, true) => POLL,
            (false, false) => dull,
        };
        dull = if news || empty {
            POLL
        } else {
            (dull * 2).min(MAX_BACKOFF)
        };
        tokio::time::sleep(pause).await;
    }
}

enum Listing {
    /// A fragment that no operator listed before.
    New(Key),
    /// The first listing of a known fragment by this operator.
    Copy,
    Repeated,
    /// HLS cannot play a data track.
    Unplayable,
}

/// Every fragment that some operator listed, by its signed identity.
#[derive(Default)]
struct Index {
    stream: Option<(TaikaiEventId, TaikaiStreamId)>,
    fragments: BTreeMap<Key, Arc<Located>>,
    data_tracks: BTreeSet<String>,
}

impl Index {
    fn add(&mut self, operator: usize, sequence: u64, evidence: Evidence) -> Result<Listing> {
        let envelope = &evidence.envelope;
        let stream = (envelope.event_id.clone(), envelope.stream_id.clone());
        if self.stream.get_or_insert_with(|| stream.clone()) != &stream {
            return Err("a paid opening covers one event and stream, but the publisher signed another one with it".into());
        }
        let key = evidence.key();
        if envelope.track.kind == TaikaiTrackKind::Data {
            if self.data_tracks.insert(key.1.clone()) {
                eprintln!(
                    "taikai_viewer: leaving out the data track `{}`, which HLS cannot play",
                    key.1
                );
            }
            return Ok(Listing::Unplayable);
        }
        if let Some(known) = self.fragments.get(&key) {
            if known.evidence.envelope.ingest.manifest_hash != envelope.ingest.manifest_hash {
                return Err(format!(
                    "the publisher signed two different fragments for `{}` sequence {}; keeping the first",
                    key.1, key.0
                )
                .into());
            }
            let earlier = known
                .places
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(operator, sequence);
            return Ok(earlier.map_or(Listing::Copy, |_| Listing::Repeated));
        }
        let located = Located {
            evidence,
            places: Mutex::new(BTreeMap::from([(operator, sequence)])),
        };
        self.fragments.insert(key.clone(), Arc::new(located));
        Ok(Listing::New(key))
    }

    /// Whether the listed fragments can be the first ones of a stream. A rendition whose first
    /// fragment is only a little late is then still unknown.
    fn just_begun(&self) -> bool {
        let edge = |key: Option<(&Key, _)>| key.map(|((sequence, _), _)| *sequence);
        let first = edge(self.fragments.first_key_value());
        let last = edge(self.fragments.last_key_value());
        first
            .zip(last)
            .is_some_and(|(first, last)| last - first < NEW_STREAM)
    }

    /// How long the other renditions may take after the first fragment. A player that reads
    /// the list of renditions too early never asks for the missing one, so this is a little
    /// more than one fragment.
    fn unfolding(&self) -> Duration {
        self.fragments.values().next().map_or(START_GRACE, |first| {
            let (start, end) = first.evidence.span();
            START_GRACE.max(Duration::from_micros(end - start) * 5 / 4)
        })
    }

    /// Renditions at each media sequence number.
    fn listed(&self) -> BTreeMap<u64, BTreeSet<String>> {
        let mut listed = BTreeMap::<_, BTreeSet<_>>::new();
        for (sequence, rendition) in self.fragments.keys() {
            listed
                .entry(*sequence)
                .or_default()
                .insert(rendition.clone());
        }
        listed
    }
}

/// Totals of one session. Latency runs from the publisher's signature to the playlist
/// update. The encoder and the length of the fragment come on top of it.
struct Report {
    started: Instant,
    started_unix_ms: u64,
    first_slot_ms: Option<u64>,
    slots: u64,
    gaps: u64,
    fragments: u64,
    bytes: u64,
    recovered: u64,
    skipped_slots: u64,
    /// The first and last media sequence number of a recording.
    range: Option<(u64, u64)>,
    max_skew_micros: u64,
    shards: BTreeMap<usize, u64>,
    /// Operators whose fragments a recording could not list completely.
    unlisted: Vec<usize>,
    /// Counts in steps of 50 ms. The last step holds everything above.
    latency: Vec<u64>,
    max_latency_ms: u64,
}

const LATENCY_STEP_MS: u64 = 50;
const LATENCY_STEPS: usize = 1200;

impl Report {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            started_unix_ms: unix_ms(),
            first_slot_ms: None,
            slots: 0,
            gaps: 0,
            fragments: 0,
            bytes: 0,
            recovered: 0,
            skipped_slots: 0,
            range: None,
            max_skew_micros: 0,
            shards: BTreeMap::new(),
            unlisted: Vec::new(),
            latency: vec![0; LATENCY_STEPS],
            max_latency_ms: 0,
        }
    }

    fn supplied(&mut self, supply: &Supply) {
        self.recovered += u64::from(supply.recovered);
        for (operator, shards) in &supply.shards {
            *self.shards.entry(*operator).or_default() += shards;
        }
    }

    fn slot(&mut self, slot: &Slot, renditions: usize, signed_unix_ms: Option<u64>) {
        if !slot.media.is_empty() {
            let elapsed = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
            self.first_slot_ms.get_or_insert(elapsed);
        }
        self.slots += 1;
        self.fragments += slot.media.len() as u64;
        self.gaps += renditions.saturating_sub(slot.media.len()) as u64;
        self.bytes += slot.media.values().map(|media| media.bytes).sum::<u64>();
        self.max_skew_micros = self
            .max_skew_micros
            .max(slot.skew_micros().unwrap_or_default());
        // Fragments from before this session say nothing about the delay at the live edge.
        if let Some(signed) = signed_unix_ms.filter(|signed| *signed >= self.started_unix_ms) {
            let latency_ms = unix_ms().saturating_sub(signed);
            let step = usize::try_from(latency_ms / LATENCY_STEP_MS).unwrap_or(usize::MAX);
            self.latency[step.min(LATENCY_STEPS - 1)] += 1;
            self.max_latency_ms = self.max_latency_ms.max(latency_ms);
        }
    }

    /// Upper bound of the step that holds the requested share of slots.
    fn latency_ms(&self, percent: u64) -> Option<u64> {
        let total: u64 = self.latency.iter().sum();
        let wanted = (total * percent).div_ceil(100).max(1);
        let mut seen = 0;
        self.latency
            .iter()
            .position(|count| {
                seen += count;
                seen >= wanted
            })
            .map(|step| ((step as u64 + 1) * LATENCY_STEP_MS).min(self.max_latency_ms))
    }

    fn json(&self, client: &Client, mode: &str) -> Value {
        let mut root = Map::new();
        root.insert("verification".into(), Value::from("pinned_publisher"));
        root.insert("mode".into(), Value::from(mode));
        for (name, value) in [
            ("slots", self.slots),
            ("fragments", self.fragments),
            ("bytes", self.bytes),
            ("gaps", self.gaps),
            ("skipped_slots", self.skipped_slots),
            ("recovered_fragments", self.recovered),
            ("max_track_skew_us", self.max_skew_micros),
        ] {
            root.insert(name.into(), Value::from(value));
        }
        for (name, value) in [
            ("startup_ms", self.first_slot_ms),
            ("latency_p50_ms", self.latency_ms(50)),
            ("latency_p95_ms", self.latency_ms(95)),
            ("latency_max_ms", self.latency_ms(100)),
            ("first_sequence", self.range.map(|(first, _)| first)),
            ("last_sequence", self.range.map(|(_, last)| last)),
        ] {
            root.insert(name.into(), value.map_or(Value::Null, Value::from));
        }
        root.insert("operators".into(), operators(client, &self.shards));
        let unlisted: Vec<_> = self
            .unlisted
            .iter()
            .map(|operator| client.operators[*operator].name().to_owned())
            .collect();
        root.insert("operators_not_listed".into(), names(unlisted.iter()));
        Value::Object(root)
    }

    fn metrics(&self) -> String {
        let mut text = String::new();
        for (name, value) in [
            ("slots_total", self.slots),
            ("fragments_total", self.fragments),
            ("bytes_total", self.bytes),
            ("gaps_total", self.gaps),
            ("skipped_slots_total", self.skipped_slots),
            ("recovered_fragments_total", self.recovered),
            (
                "latency_p50_milliseconds",
                self.latency_ms(50).unwrap_or_default(),
            ),
            (
                "latency_p95_milliseconds",
                self.latency_ms(95).unwrap_or_default(),
            ),
            ("latency_max_milliseconds", self.max_latency_ms),
        ] {
            text.push_str(&format!("taikai_viewer_live_{name} {value}\n"));
        }
        text
    }
}

fn names<'a>(names: impl Iterator<Item = &'a String>) -> Value {
    Value::Array(names.map(|name| Value::from(name.clone())).collect())
}

/// Shards by operator address.
fn operators(client: &Client, shards: &BTreeMap<usize, u64>) -> Value {
    Value::Object(
        shards
            .iter()
            .map(|(operator, count)| {
                let name = client.operators[*operator].name().to_owned();
                (name, Value::from(*count))
            })
            .collect(),
    )
}

/// Run remote playback to its end.
pub(super) fn run(args: ParsedArgs) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()?;
    let client = Arc::new(Client::new(&args.remote, &args.playback)?);
    let options = Arc::new(args.playback);
    let output = options.output.clone().ok_or("--operator needs --hls-out")?;
    let played: Result<(Report, Result<()>)> = runtime.block_on(async {
        if args.remote.recording {
            // Staged files are removed when the recording is dropped.
            return tokio::select! {
                result = record(&client, &options, args.remote.allow_gaps) => {
                    result.map(|report| (report, Ok(())))
                }
                () = interrupted() => Err("interrupted, so nothing was saved".into()),
            };
        }
        let window = options
            .live_window
            .map_or(DEFAULT_WINDOW, NonZeroUsize::get);
        let publisher = options.publisher.as_ref().ok_or("missing publisher pin")?;
        let stream = options.stream.ok_or("missing stream pin")?;
        let directory = LiveDirectory::open(&output, publisher, stream, window)?;
        let mut session = Session::new(&client, directory, window);
        session.metrics = args.metrics_out.clone();
        session.idle = args.remote.exit_after_idle;
        let ended = tokio::select! {
            result = session.follow(&client, &options) => result,
            () = interrupted() => {
                eprintln!("taikai_viewer: stopped. The same command continues this playback");
                Ok(())
            }
        };
        Ok((session.report, ended))
    });
    // Requests that lost a race may still be waiting for a slow operator.
    runtime.shutdown_background();
    let (report, ended) = played?;
    // What was played until then counts, also if playback ended with an error.
    let mode = if args.remote.recording {
        "recording"
    } else {
        "live"
    };
    let summary = report.json(&client, mode);
    let written = write_report(
        args.metrics_out.as_deref(),
        args.summary_out.as_deref(),
        &report,
        &summary,
    );
    if let (Err(_), Err(error)) = (&ended, &written) {
        eprintln!("taikai_viewer: cannot write the summary: {error}");
    }
    ended.and(written)
}

fn write_report(
    metrics_out: Option<&std::path::Path>,
    summary_out: Option<&std::path::Path>,
    report: &Report,
    summary: &Value,
) -> Result<()> {
    if let Some(path) = metrics_out {
        write_output_bytes(path, "metrics output", report.metrics().as_bytes())?;
    }
    match summary_out {
        Some(path) => {
            let text = json::to_json_pretty(summary)?;
            write_output_bytes(path, "summary output", text.as_bytes())?;
        }
        None => println!("{}", json::to_json(summary)?),
    }
    Ok(())
}

/// Wait until the user or the system asks this program to end.
async fn interrupted() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                Ok(()) = tokio::signal::ctrl_c() => return,
                Some(()) = terminate.recv() => return,
                else => {}
            }
        }
    }
    if tokio::signal::ctrl_c().await.is_err() {
        // Without a handler the system ends the program by itself.
        std::future::pending::<()>().await;
    }
}

fn polls(
    client: &Arc<Client>,
    options: &Arc<Options>,
    lookback: Option<u64>,
) -> (JoinSet<()>, mpsc::Receiver<Event>) {
    let (sender, events) = mpsc::channel(64);
    let mut tasks = JoinSet::new();
    for operator in 0..client.operators.len() {
        tasks.spawn(poll(
            Arc::clone(client),
            Arc::clone(options),
            operator,
            lookback,
            sender.clone(),
        ));
    }
    (tasks, events)
}

/// State of one live session.
struct Session {
    directory: LiveDirectory,
    assembler: Assembler,
    index: Index,
    supplies: HashMap<Key, (Supply, Duration)>,
    running: HashMap<Key, AbortHandle>,
    report: Report,
    window: usize,
    metrics: Option<std::path::PathBuf>,
    idle: Option<Duration>,
}

impl Session {
    fn new(client: &Client, directory: LiveDirectory, window: usize) -> Self {
        eprintln!(
            "taikai_viewer: following {} operator(s), {window} fragments per playlist",
            client.operators.len()
        );
        Self {
            assembler: Assembler::new(window as u64, HOLD, directory.last(), directory.seen()),
            directory,
            index: Index::default(),
            supplies: HashMap::new(),
            running: HashMap::new(),
            report: Report::new(),
            window,
            metrics: None,
            idle: None,
        }
    }

    /// Play until the stream has ended. Dropping this keeps the playlists open, so that the
    /// next session goes on with them.
    async fn follow(&mut self, client: &Arc<Client>, options: &Arc<Options>) -> Result<()> {
        // DA sequences are shared by all renditions, so look back over enough of them.
        let renditions = self.directory.seen().len().max(4);
        let lookback = (self.window * renditions * 2) as u64;
        let (_polls, mut events) = polls(client, options, Some(lookback));
        let mut fetches = JoinSet::<(Key, Option<Fetched>)>::new();
        let mut caught_up = BTreeSet::new();
        // When the live edge of enough operators is known, and until when a stream that has
        // just begun can still show another rendition.
        let mut edge_at: Option<Instant> = self.assembler.started().then(Instant::now);
        let mut unfolded_at = Instant::now();
        let mut progress = Instant::now();
        loop {
            let now = Instant::now();
            let start_at = edge_at.map(|at| {
                if self.index.just_begun() {
                    at.max(unfolded_at)
                } else {
                    at
                }
            });
            if start_at.is_some_and(|at| at <= now) && !self.assembler.started() {
                self.assembler.start(&self.index.listed());
            }
            self.advance(client)?;
            if self.assembler.started() {
                self.dispatch(client, &mut fetches);
            }
            // Whatever is ready is shown first. A fetch that never succeeds does not count, and
            // while no operator answers nobody knows whether the stream goes on.
            let idle_at = self
                .idle
                .filter(|_| self.directory.last().is_some() && self.assembler.deadline().is_none())
                .map(|idle| idle_from(progress, client.silent_until()) + idle);
            if idle_at.is_some_and(|at| at <= Instant::now()) {
                break;
            }
            let wake = [
                self.assembler.deadline(),
                idle_at,
                start_at.filter(|_| !self.assembler.started() && !self.index.fragments.is_empty()),
            ]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or_else(|| now + Duration::from_secs(60));
            tokio::select! {
                event = events.recv() => match event.ok_or("operator polling stopped")? {
                    Event::Fragment { operator, sequence, evidence } => {
                        match self.listed(operator, sequence, *evidence) {
                            Ok(true) => {
                                progress = Instant::now();
                                if self.index.fragments.len() == 1 {
                                    unfolded_at = progress + self.index.unfolding();
                                }
                            }
                            Ok(false) => {}
                            Err(error) => notice(client, operator, &error.to_string()),
                        }
                    }
                    Event::CaughtUp(operator) => {
                        caught_up.insert(operator);
                        let now = Instant::now();
                        let at = if caught_up.len() == client.operators.len() {
                            now
                        } else {
                            now + START_GRACE
                        };
                        edge_at = Some(edge_at.map_or(at, |known| known.min(at)));
                    }
                    Event::Notice { operator, message }
                    | Event::Failing { operator, message, lost: false } => {
                        notice(client, operator, &message);
                    }
                    Event::Failing { lost: true, .. } | Event::Head { .. } => {}
                },
                Some(done) = fetches.join_next() => {
                    // An aborted fetch belongs to a slot that is already gone.
                    if let Ok((key, fetched)) = done {
                        self.running.remove(&key);
                        if let Some(fetched) = fetched {
                            progress = Instant::now();
                            self.supplies.insert(key.clone(), (fetched.supply, fetched.elapsed));
                            self.assembler.ready(key, fetched.ready, Instant::now());
                        }
                    }
                }
                () = tokio::time::sleep_until(wake.into()) => {}
            }
        }
        self.directory.finish()
    }

    /// Record a verified listing. Returns whether it is new and can still be shown.
    fn listed(&mut self, operator: usize, sequence: u64, evidence: Evidence) -> Result<bool> {
        let span = evidence.span();
        let Listing::New(key) = self.index.add(operator, sequence, evidence)? else {
            return Ok(false);
        };
        if let Err(error) = self.assembler.announce(key.0, &key.1, span) {
            self.index.fragments.remove(&key);
            return Err(error);
        }
        let wanted = !self.assembler.started() || self.assembler.wants(key.0);
        if !wanted {
            self.index.fragments.remove(&key);
        }
        Ok(wanted)
    }

    /// Release every slot that is due and refresh the playlists.
    fn advance(&mut self, client: &Client) -> Result<()> {
        let skipped = self.assembler.catch_up();
        if skipped != 0 {
            // What was published while no viewer ran is not a loss of this session.
            if self.report.slots != 0 {
                self.report.skipped_slots += skipped;
            }
            eprintln!("taikai_viewer: {skipped} fragments behind, rejoining the live edge");
        }
        while let Some(release) = self.assembler.release(Instant::now()) {
            let sequence = release.sequence;
            for rendition in &release.dropped {
                eprintln!(
                    "taikai_viewer: `{rendition}` keeps arriving too late, so playback goes on without it and tries it again from time to time"
                );
            }
            let signed = release.parts.values().map(|part| part.signed_unix_ms).min();
            let renditions = release.expected.clone();
            let slot = tokio::task::block_in_place(|| self.directory.append(release))?;
            let latency = signed.map(|signed| unix_ms().saturating_sub(signed));
            self.report.slot(slot, renditions.len(), signed);
            let mut entry = Map::new();
            entry.insert("sequence".into(), Value::from(sequence));
            entry.insert("renditions".into(), names(slot.media.keys()));
            let missing = renditions.iter().filter(|id| !slot.media.contains_key(*id));
            entry.insert("missing".into(), names(missing));
            entry.insert("discontinuity".into(), Value::from(slot.discontinuity));
            entry.insert(
                "latency_ms".into(),
                latency.map_or(Value::Null, Value::from),
            );
            entry.insert(
                "track_skew_us".into(),
                slot.skew_micros().map_or(Value::Null, Value::from),
            );
            let mut shards = BTreeMap::<usize, u64>::new();
            let mut fetch = Duration::ZERO;
            let mut recovered = 0_u64;
            for id in slot.media.keys() {
                if let Some((supply, elapsed)) = self.supplies.remove(&(sequence, id.clone())) {
                    self.report.supplied(&supply);
                    recovered += u64::from(supply.recovered);
                    fetch = fetch.max(elapsed);
                    for (operator, count) in supply.shards {
                        *shards.entry(operator).or_default() += count;
                    }
                }
            }
            let fetch_ms = u64::try_from(fetch.as_millis()).unwrap_or(u64::MAX);
            entry.insert("fetch_ms".into(), Value::from(fetch_ms));
            entry.insert("recovered".into(), Value::from(recovered));
            entry.insert("shards".into(), operators(client, &shards));
            println!("{}", json::to_json(&Value::Object(entry))?);
            if let Some(path) = &self.metrics
                && let Err(error) =
                    write_output_bytes(path, "metrics output", self.report.metrics().as_bytes())
            {
                // Playback is worth more than its statistics.
                eprintln!("taikai_viewer: cannot update the metrics file: {error}");
            }
        }
        // Forget everything in front of the window, including fetches that came too late.
        if self.assembler.started() {
            let assembler = &self.assembler;
            self.index.fragments.retain(|key, _| assembler.wants(key.0));
            self.supplies.retain(|key, _| assembler.wants(key.0));
            self.running.retain(|key, task| {
                let wanted = assembler.lacks(key);
                if !wanted {
                    task.abort();
                }
                wanted
            });
        }
        Ok(())
    }

    /// Fetch every wanted fragment that is neither complete nor on its way.
    fn dispatch(&mut self, client: &Arc<Client>, fetches: &mut JoinSet<(Key, Option<Fetched>)>) {
        for (key, located) in &self.index.fragments {
            if self.running.contains_key(key)
                || self.supplies.contains_key(key)
                || !self.assembler.lacks(key)
            {
                continue;
            }
            let (client, located) = (Arc::clone(client), Arc::clone(located));
            let name = key.clone();
            // The slot's deadline ends the retries by aborting this task.
            let task = fetches.spawn(async move {
                let mut wait = POLL;
                let mut held = BTreeMap::new();
                loop {
                    match client.fragment(&located, &mut held).await {
                        Ok(fetched) => return (name, Some(fetched)),
                        Err(error) => {
                            eprintln!(
                                "taikai_viewer: `{}` sequence {} is not complete yet: {error}",
                                name.1, name.0
                            );
                            tokio::time::sleep(wait).await;
                            wait = (wait * 2).min(MAX_BACKOFF);
                        }
                    }
                }
            });
            self.running.insert(key.clone(), task);
        }
    }
}

fn notice(client: &Client, operator: usize, message: &str) {
    eprintln!(
        "taikai_viewer: {}: {message}",
        client.operators[operator].name()
    );
}

/// Decides how long a recording waits for listings. An operator that only repeats what others
/// have listed, or that never ends, must not hold it up.
struct Listening {
    begun: Instant,
    news: Instant,
    copies: u32,
    cap: Option<Instant>,
}

impl Listening {
    fn new(now: Instant) -> Self {
        Self {
            begun: now,
            news: now,
            copies: 0,
            cap: None,
        }
    }

    fn news(&mut self, now: Instant) {
        self.news = now;
        self.copies = 0;
    }

    fn copy(&mut self) {
        self.copies = self.copies.saturating_add(1);
    }

    /// One operator has listed all its fragments. The others get several times as long.
    fn complete(&mut self, now: Instant) {
        self.cap
            .get_or_insert(now + (now - self.begun) * 4 + QUIET * 4);
    }

    fn limit(&self) -> Instant {
        let limit = self.news + QUIET + PER_COPY * self.copies;
        self.cap.map_or(limit, |cap| cap.min(limit))
    }
}

/// List everything that the operators retain, and return the operators that could not be read
/// to their end. Fails if that is true of all of them. Without `allow_gaps` it also fails if
/// one of them holds more than the others.
async fn list_all(
    client: &Arc<Client>,
    options: &Arc<Options>,
    allow_gaps: bool,
) -> Result<(Index, Vec<usize>)> {
    let (mut tasks, mut events) = polls(client, options, None);
    let mut index = Index::default();
    let mut heads = BTreeMap::new();
    let mut useful = BTreeSet::new();
    let mut complete = BTreeSet::new();
    let mut lost = BTreeSet::new();
    let mut reasons = BTreeMap::new();
    let mut listening = Listening::new(Instant::now());
    while complete.union(&lost).count() < client.operators.len() {
        let limit = listening.limit().into();
        let Ok(event) = tokio::time::timeout_at(limit, events.recv()).await else {
            break;
        };
        match event.ok_or("operator polling stopped")? {
            Event::Head { operator, head } => {
                heads.insert(operator, head);
            }
            Event::Fragment {
                operator,
                sequence,
                evidence,
            } => match index.add(operator, sequence, *evidence) {
                Ok(listing) => {
                    useful.insert(operator);
                    match listing {
                        // A running stream grows while the others are still being listed.
                        Listing::New(_) if !complete.contains(&operator) => {
                            listening.news(Instant::now());
                        }
                        Listing::Copy => listening.copy(),
                        Listing::New(_) | Listing::Repeated | Listing::Unplayable => {}
                    }
                }
                Err(error) => notice(client, operator, &error.to_string()),
            },
            Event::CaughtUp(operator) => {
                complete.insert(operator);
                if useful.contains(&operator) {
                    listening.complete(Instant::now());
                }
            }
            Event::Notice { operator, message } => notice(client, operator, &message),
            Event::Failing {
                operator,
                message,
                lost: given_up,
            } => {
                if given_up {
                    lost.insert(operator);
                } else {
                    notice(client, operator, &message);
                }
                reasons.insert(operator, message);
            }
        }
    }
    tasks.abort_all();
    let unlisted: Vec<_> = (0..client.operators.len())
        .filter(|operator| !complete.contains(operator))
        .collect();
    if complete.is_empty() {
        let reasons: Vec<_> = reasons.into_values().collect();
        return Err(format!(
            "no operator could be listed to its end ({}). Try again",
            if reasons.is_empty() {
                "the listings do not end".to_owned()
            } else {
                reasons.join("; ")
            }
        )
        .into());
    }
    let whole = complete.iter().filter_map(|operator| heads.get(operator));
    let whole = whole.max().copied().unwrap_or_default();
    for operator in &unlisted {
        let further = heads.get(operator).is_some_and(|head| *head > whole);
        if further && !allow_gaps {
            return Err(format!(
                "{} could not be listed to its end, and it holds more of this stream than the other operators. Try again, or leave it out to save what the others hold",
                client.operators[*operator].name()
            )
            .into());
        }
        notice(
            client,
            *operator,
            "could not be listed to its end, so fragments that only this operator holds are missing",
        );
    }
    Ok((index, unlisted))
}

/// Verified fragments of a recording, staged beside their final place.
struct Saved<'a> {
    options: &'a Options,
    timeline: Timeline,
    report: Report,
}

impl Saved<'_> {
    fn add(&mut self, located: &Located, fetched: &Fetched) -> Result<()> {
        self.report.supplied(&fetched.supply);
        self.timeline.push(
            &located.evidence.envelope,
            &fetched.ready.payload,
            fetched.ready.digest,
            self.options,
        )?;
        self.report.fragments += 1;
        self.report.bytes += fetched.ready.payload.len() as u64;
        let (sequence, _) = located.evidence.key();
        let range = self.report.range.get_or_insert((sequence, sequence));
        range.1 = sequence;
        Ok(())
    }
}

/// Save every fragment that the operators still retain as one presentation. Without
/// `allow_gaps` it covers what all renditions share and has no holes.
async fn record(client: &Arc<Client>, options: &Arc<Options>, allow_gaps: bool) -> Result<Report> {
    let output = options.output.as_deref().ok_or("missing --hls-out")?;
    if output.join(super::live::STATE).exists() {
        return Err(format!(
            "`{}` belongs to live playback; choose another --hls-out directory",
            output.display()
        )
        .into());
    }
    #[cfg(unix)]
    let _claim = super::claim_recording_directory(output)?;
    let mut saved = Saved {
        options,
        timeline: Timeline::default(),
        report: Report::new(),
    };
    let (index, unlisted) = list_all(client, options, allow_gaps).await?;
    saved.report.unlisted = unlisted;
    let listed = index.listed();
    let mut ranges = BTreeMap::<&String, (u64, u64)>::new();
    for (sequence, rendition) in index.fragments.keys() {
        let range = ranges.entry(rendition).or_insert((*sequence, *sequence));
        range.1 = *sequence;
    }
    let whole = |sequence: &&u64| listed[*sequence].len() == ranges.len();
    let edges = |all: bool| {
        let mut sequences = listed.keys().filter(|sequence| all || whole(sequence));
        let first = *sequences.next()?;
        Some((first, sequences.next_back().map_or(first, |last| *last)))
    };
    // A running stream has ragged ends. The recording covers what all renditions share.
    let (Some(retained), Some(range)) = (edges(true), edges(allow_gaps)) else {
        return Err(if listed.is_empty() {
            "no operator retains a fragment of this stream. Nothing is published yet, or it has expired"
        } else {
            "no fragment number exists in every rendition. Use --allow-gaps to save what there is"
        }
        .into());
    };
    let (first, last) = range;
    super::hls::require_range(first, last)?;
    if range != retained {
        let ranges: Vec<_> = ranges
            .iter()
            .map(|(rendition, (first, last))| format!("{rendition} {first} to {last}"))
            .collect();
        eprintln!(
            "taikai_viewer: saving fragments {first} to {last}, which all renditions have ({}). --allow-gaps saves all",
            ranges.join(", ")
        );
    }
    if !allow_gaps {
        let present = listed.range(first..=last).map(|(sequence, _)| sequence);
        let mut next = first;
        let hole = present.filter(whole).find(|sequence| {
            let expected = std::mem::replace(&mut next, **sequence + 1);
            **sequence != expected
        });
        if let Some(behind) = hole {
            return Err(format!(
                "no operator lists every rendition of the fragment before sequence {behind}. Use --allow-gaps to save the rest"
            )
            .into());
        }
    }
    let renditions = ranges.len() as u64;
    let wanted: Vec<_> = index
        .fragments
        .range((first, String::new())..)
        .take_while(|((sequence, _), _)| *sequence <= last)
        .map(|(_, located)| Arc::clone(located))
        .collect();
    let mut fetched = futures::stream::iter(wanted)
        .map(|located| async move {
            let result = client.fetch(&located).await;
            (located, result)
        })
        .buffered(MAX_FRAGMENTS);
    // The oldest fragments can expire while the listing runs. Until one complete slot was
    // fetched, a lost fragment moves the start behind its slot.
    let mut begun = allow_gaps;
    let mut start = Vec::<(Arc<Located>, Fetched)>::new();
    let mut expired = None;
    while let Some((located, result)) = fetched.next().await {
        let (sequence, rendition) = located.evidence.key();
        let ended = start
            .first()
            .is_some_and(|(earlier, _)| earlier.evidence.key().0 != sequence);
        if ended {
            begun = true;
            for (located, fetched) in start.drain(..) {
                saved.add(&located, &fetched)?;
            }
        }
        match result {
            Ok(fetched) if begun => saved.add(&located, &fetched)?,
            Ok(fetched) => {
                if expired != Some(sequence) {
                    start.push((located, fetched));
                }
            }
            Err(Shortage::Lost) if !begun => {
                start.clear();
                expired = Some(sequence);
            }
            Err(error) => {
                let problem = format!(
                    "cannot recover `{rendition}` sequence {sequence} from any operator: {error}"
                );
                if !allow_gaps {
                    return Err(format!("{problem}. Use --allow-gaps to save the rest").into());
                }
                eprintln!("taikai_viewer: {problem}");
            }
        }
    }
    drop(fetched);
    for (located, fetched) in start {
        saved.add(&located, &fetched)?;
    }
    let Saved {
        timeline,
        mut report,
        ..
    } = saved;
    if report.fragments == 0 {
        return Err(
            "no operator holds enough shards of any listed fragment. They may have expired".into(),
        );
    }
    if let Some(expired) = expired {
        eprintln!(
            "taikai_viewer: fragments up to {expired} have expired at every operator, so the recording starts behind them"
        );
    }
    let mut staged = Vec::new();
    let recording = timeline.finish(options, allow_gaps, &mut staged)?;
    report.slots = recording.slots;
    report.gaps = (recording.slots * renditions).saturating_sub(report.fragments);
    report.max_skew_micros = recording.max_skew_micros;
    publish_staged_outputs(staged)?;
    Ok(report)
}

#[cfg(test)]
#[path = "remote_tests.rs"]
mod tests;
