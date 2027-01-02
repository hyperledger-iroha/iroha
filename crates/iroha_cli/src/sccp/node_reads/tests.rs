//! Repeated reads and reading ahead, with the errors that the real client makes of an answer.

use super::{super::origin, *};
use iroha::{
    data_model::{
        DATA_MODEL_VERSION, sumeragi_finality::SumeragiFinalityVerifier,
        testing::native_finality::NativeFinalityFixture,
    },
    http::{HttpTransport, Response, StatusCode, TransportFuture, TransportRequest},
};
use std::{
    cell::RefCell,
    sync::{Arc, Condvar, LazyLock, Mutex},
};

const SCOPE: SumeragiRootScope = SumeragiRootScope::Global;

/// A part of an address, and the status and body with which one question there is refused.
type Refusal = (&'static str, u16, &'static str);

/// A node with the certified blocks from genesis on. It refuses before it serves.
#[derive(Clone)]
pub(in crate::sccp) struct Node {
    proofs: Arc<Vec<SumeragiFinalityProof>>,
    refusals: Arc<Mutex<Vec<Refusal>>>,
    asked: Arc<Mutex<Vec<String>>>,
}

impl std::fmt::Debug for Node {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Node")
    }
}

impl Node {
    pub fn new(
        proofs: Vec<SumeragiFinalityProof>,
        refusals: impl IntoIterator<Item = Refusal>,
    ) -> Self {
        Self {
            proofs: Arc::new(proofs),
            refusals: Arc::new(Mutex::new(refusals.into_iter().collect())),
            asked: Arc::default(),
        }
    }

    pub fn client(&self) -> Client {
        let mut config = crate::fallback_config();
        // The World is served over HTTPS only, and a node on this computer has no pace.
        config.torii_api_url = "https://localhost/".parse().unwrap();
        Client::builder(config)
            .http_transport(Arc::new(self.clone()))
            .build()
            .unwrap()
    }

    /// The addresses of all questions, and nothing of their contents.
    pub fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    fn blocks(&self, from: u64, to: u64) -> &[SumeragiFinalityProof] {
        let index = |height: u64| usize::try_from(height).unwrap();
        &self.proofs[index(from) - 1..index(to)]
    }

    fn answer(&self, path: &str) -> (u16, &'static str, Vec<u8>) {
        const JSON: &str = "application/json";
        const NORITO: &str = "application/x-norito";
        let mut refusals = self.refusals.lock().unwrap();
        if let Some(at) = refusals.iter().position(|one| path.contains(one.0)) {
            let (_, status, body) = refusals.remove(at);
            return (status, JSON, body.into());
        }
        if path == "/v1/node/capabilities" {
            let version = format!("{{\"data_model_version\":{DATA_MODEL_VERSION}}}");
            return (200, JSON, version.into_bytes());
        }
        let heights = path.strip_prefix("/v1/bridge/finality/").unwrap();
        let wire = if let Some(ends) = heights.strip_prefix("interval/") {
            let (from, to) = ends.split_once('/').unwrap();
            let blocks = self.blocks(from.parse().unwrap(), to.parse().unwrap());
            norito::encode_canonical(&blocks.to_vec())
        } else {
            let height = heights.parse().unwrap();
            norito::encode_canonical(&self.blocks(height, height)[0])
        };
        (200, NORITO, wire.unwrap())
    }
}

impl HttpTransport for Node {
    fn send_blocking(&self, request: TransportRequest) -> Result<Response<Vec<u8>>> {
        let path = request.url.path().to_owned();
        let (status, content_type, body) = self.answer(&path);
        self.asked.lock().unwrap().push(path);
        Ok(Response::builder()
            .status(status)
            .header("content-type", content_type)
            .body(body)?)
    }

    fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
        Box::pin(async move { self.send_blocking(request) })
    }
}

/// Blocks 1 to `height` of one chain, and the verifier as a command builds it.
fn chain(
    height: u64,
    genesis_time_ms: u64,
) -> (Vec<SumeragiFinalityProof>, SumeragiFinalityVerifier) {
    let mut native = NativeFinalityFixture::start_at("node-reads", genesis_time_ms);
    let mut proofs = vec![native.genesis_proof().clone()];
    for _ in 2..=height {
        let block = native.block_with_submitted_work(native.next_header());
        proofs.push(native.certify(block));
    }
    let committee = native.genesis_proof().committee.clone();
    let genesis =
        SumeragiFinalityVerifier::new(native.genesis(), native.chain_id(), committee).unwrap();
    (proofs, genesis)
}

/// A time that passes only while everybody waits, so that minutes of several people take no time
/// here. Each of them has a clock, and only the one whose clock is behind goes on.
struct Time {
    clocks: Mutex<Vec<Duration>>,
    moved: Condvar,
}

impl Time {
    fn of(people: usize) -> Arc<Self> {
        Arc::new(Self {
            clocks: Mutex::new(vec![Duration::ZERO; people]),
            moved: Condvar::new(),
        })
    }
}

struct Person {
    time: Arc<Time>,
    number: usize,
}

impl Person {
    fn now(&self) -> Duration {
        self.time.clocks.lock().unwrap()[self.number]
    }

    fn sleep(&self, pause: Duration) {
        let mut clocks = self.time.clocks.lock().unwrap();
        clocks[self.number] += pause;
        self.time.moved.notify_all();
        let own = (clocks[self.number], self.number);
        let others_first = |clocks: &mut Vec<Duration>| {
            let mut all = clocks.iter().zip(0..);
            all.any(|(clock, number)| (*clock, number) < own)
        };
        drop(self.time.moved.wait_while(clocks, others_first).unwrap());
    }
}

impl Drop for Person {
    /// Nobody waits for someone who has left, also after a failure.
    fn drop(&mut self) {
        if let Ok(mut clocks) = self.time.clocks.lock() {
            clocks[self.number] = Duration::MAX;
        }
        self.time.moved.notify_all();
    }
}

static BEGIN: LazyLock<Instant> = LazyLock::new(Instant::now);

thread_local! {
    /// Who this thread is. A test alone has a time of its own.
    static ME: RefCell<Person> = RefCell::new(Person { time: Time::of(1), number: 0 });
}

/// The clock of the person of this thread.
const TEST_CLOCK: Clock = Clock {
    now: || *BEGIN + ME.with_borrow(Person::now),
    sleep: |pause| ME.with_borrow(|me| me.sleep(pause)),
};

/// A patience that does not really wait.
fn patience(limit: Duration) -> Patience {
    Patience {
        clock: TEST_CLOCK,
        ..Patience::new(limit)
    }
}

/// A turn that no other test shares.
fn turn() -> &'static Turn {
    Box::leak(Box::<Turn>::default())
}

/// All pauses until now.
fn paused(patience: &Patience) -> Duration {
    WHOLE_PATIENCE.checked_sub(patience.whole).unwrap()
}

fn height(height: u64) -> NonZeroU64 {
    NonZeroU64::new(height).unwrap()
}

/// The questions about blocks, in the order in which the node got them.
fn questions(node: &Node) -> Vec<String> {
    let blocks = |path: &String| path.strip_prefix("/v1/bridge/finality/").map(str::to_owned);
    node.asked().iter().filter_map(blocks).collect()
}

fn refused(status: StatusCode) -> eyre::Report {
    NativeReadHttpError::new(status).into()
}

/// The client tells a refusal in its own words, so the words are checked with the real client.
#[test]
fn a_read_that_is_refused_for_now_is_asked_again() {
    let (proofs, _) = chain(1, 1);
    let node = Node::new(
        proofs.clone(),
        [
            ("capabilities", 503, "busy"),
            ("finality/1", 500, r#"{"code":"busy","message":"busy"}"#),
            ("finality/1", 503, ""),
            ("finality/1", 429, "slow down"),
        ],
    );
    let client = node.client();
    let mut patience = patience(PATIENCE);
    let proof = patience
        .read(|| client.get_sumeragi_finality_proof(height(1), SCOPE))
        .unwrap();
    assert_eq!(proof.block_header.hash(), proofs[0].block_header.hash());
    assert_eq!(questions(&node), ["1"; 4]);
    // 0.2, 0.4 and 0.8 seconds at least, and a whole one where too many are reading.
    assert!(paused(&patience) >= Duration::from_millis(2_400));
    // The next question has all the patience again.
    assert_eq!((patience.left, patience.pause), (PATIENCE, FIRST_PAUSE));
}

#[test]
fn another_error_ends_the_read_at_once() {
    for status in [400, 401, 403, 404, 502] {
        let node = Node::new(Vec::new(), [("finality/1", status, "busy; status: 503 ")]);
        let client = node.client();
        let mut patience = patience(PATIENCE);
        let error = patience
            .read(|| client.get_sumeragi_finality_proof(height(1), SCOPE))
            .unwrap_err();
        assert!(!error.is::<Busy>(), "{error:#}");
        assert_eq!(questions(&node), ["1"]);
        assert_eq!(paused(&patience), Duration::ZERO);
    }
    let error = patience(PATIENCE)
        .read(|| -> Result<()> { Err(eyre!("HTTP 503; status: 503 ")) })
        .unwrap_err();
    assert!(!error.is::<Busy>());
}

#[test]
fn the_pause_is_the_one_that_the_node_asks_for() {
    let (proofs, _) = chain(1, 1);
    let busy = r#"{"code":"busy","message":"busy","details":{"retry_after_seconds":7}}"#;
    let node = Node::new(proofs, [("finality/1", 429, busy)]);
    let client = node.client();
    let mut patience = patience(PATIENCE);
    patience
        .read(|| client.get_sumeragi_finality_proof(height(1), SCOPE))
        .unwrap();
    let named = |pause: Duration, seconds| {
        let more = pause.checked_sub(Duration::from_secs(seconds)).unwrap();
        // A little longer, so that commands which were refused together do not come back together.
        assert!((FIRST_PAUSE..=2 * FIRST_PAUSE).contains(&more), "{pause:?}");
    };
    named(paused(&patience), 7);
    // The public reads of the bridge keep the header in their error.
    let http = |retry_after| Error::Http {
        operation: "sccp.finality.read",
        status: 503,
        retry_after,
        body: Vec::new(),
    };
    for seconds in [3, 0] {
        let before = paused(&patience);
        patience
            .wait(http(Some(Duration::from_secs(seconds))).into())
            .unwrap();
        named(paused(&patience).checked_sub(before).unwrap(), seconds);
    }
}

#[test]
fn the_pauses_grow_to_two_seconds_and_end_with_the_patience() {
    for _ in 0..100 {
        assert!((FIRST_PAUSE..=2 * FIRST_PAUSE).contains(&spread(FIRST_PAUSE)));
        assert!(spread(LONGEST_PAUSE) <= Duration::from_secs(2));
    }
    let mut tries = 0;
    let mut short = patience(Duration::from_secs(10));
    let error = short
        .read(|| -> Result<()> {
            tries += 1;
            Err(refused(StatusCode::SERVICE_UNAVAILABLE))
        })
        .unwrap_err();
    assert!((6..=13).contains(&tries), "{tries}");
    assert!(short.left < Duration::from_secs(2));
    assert!(error.to_string().contains("busy"), "{error:#}");
    // The caller still learns what the node said.
    let told = error.downcast_ref::<NativeReadHttpError>().unwrap();
    assert_eq!(told.status(), 503);
    // Nobody waits for a pause that is longer than the patience.
    let error = patience(Duration::from_secs(10))
        .wait(
            Error::Http {
                operation: "sccp.finality.read",
                status: 429,
                retry_after: Some(Duration::from_secs(600)),
                body: Vec::new(),
            }
            .into(),
        )
        .unwrap_err();
    assert!(error.to_string().contains("600 s"), "{error:#}");
}

/// A request can hang for a while before it is refused. Nobody waits longer because of that.
#[test]
fn the_time_until_a_refusal_counts_like_a_pause() {
    let slow = |seconds| (TEST_CLOCK.sleep)(Duration::from_secs(seconds));
    let mut tries = 0;
    let error = patience(PATIENCE)
        .read(|| -> Result<()> {
            tries += 1;
            slow(50);
            Err(refused(StatusCode::SERVICE_UNAVAILABLE))
        })
        .unwrap_err();
    assert!(error.is::<Busy>(), "{error:#}");
    assert_eq!(tries, 3);
    // In a walk each answer renews the two minutes, but not the half hour. The time of an answer
    // does not count.
    let proof = chain(1, 1).0.remove(0);
    let mut asked = 0;
    let mut walk = Certificates::new(u64::MAX, |from: NonZeroU64, to: NonZeroU64| {
        asked += 1;
        slow(60);
        if asked % 2 == 0 {
            return Err(refused(StatusCode::INTERNAL_SERVER_ERROR));
        }
        let blocks = usize::try_from(to.get() - from.get() + 1)?;
        Ok(vec![proof.clone(); blocks])
    });
    walk.patience = patience(PATIENCE);
    let error = (1..).find_map(|at| walk.read(height(at)).err()).unwrap();
    assert!(error.is::<Busy>(), "{error:#}");
    drop(walk);
    assert_eq!(asked, 60);
}

#[test]
fn a_walk_asks_for_many_blocks_at_once() {
    let (proofs, genesis) = chain(12, 1);
    let node = Node::new(proofs, [("interval/2/12", 500, "")]);
    let mut walk = certificates(node.client(), SCOPE, 12);
    walk.patience = patience(PATIENCE);
    let tip = origin::certified_tip(&mut genesis.clone(), None, 12, |at| walk.read(at)).unwrap();
    assert_eq!(tip.height(), 12);
    // After a refusal it asks for half as many, and then for more again.
    assert_eq!(
        questions(&node),
        ["1", "interval/2/12", "interval/2/6", "interval/7/12"]
    );
    // Where too many are reading it asks for as many blocks again, not more often.
    let node = Node::new(node.proofs.to_vec(), [("interval/2/12", 429, "")]);
    let mut walk = certificates(node.client(), SCOPE, 12);
    walk.patience = patience(PATIENCE);
    origin::certified_tip(&mut genesis.clone(), None, 12, |at| walk.read(at)).unwrap();
    assert_eq!(questions(&node), ["1", "interval/2/12", "interval/2/12"]);
    // A block out of turn comes alone, like the first one.
    walk.read(height(5)).unwrap();
    walk.read(height(6)).unwrap();
    assert_eq!(questions(&node)[3..], ["5", "interval/6/12"]);
}

/// A server on the way may not know the address of many blocks, or cut a large answer off.
#[test]
fn a_walk_goes_on_with_single_blocks_where_many_fail() {
    let (proofs, genesis) = chain(6, 1);
    let node = Node::new(proofs, [("interval/", 404, "")]);
    let mut walk = certificates(node.client(), SCOPE, 6);
    origin::certified_tip(&mut genesis.clone(), None, 6, |at| walk.read(at)).unwrap();
    assert_eq!(
        questions(&node),
        ["1", "interval/2/6", "2", "3", "4", "5", "6"]
    );
    // An error that says nothing about the address costs one single block, and then the answers
    // are shorter.
    let (proofs, genesis) = chain(12, 1);
    let node = Node::new(proofs, [("interval/", 502, "")]);
    let mut walk = certificates(node.client(), SCOPE, 12);
    origin::certified_tip(&mut genesis.clone(), None, 12, |at| walk.read(at)).unwrap();
    assert_eq!(
        questions(&node),
        ["1", "interval/2/12", "2", "interval/3/7", "interval/8/12"]
    );
    // What a single block cannot have either is the end.
    let node = Node::new(Vec::new(), [("finality/1", 404, "")]);
    let error = certificates(node.client(), SCOPE, 6)
        .read(height(1))
        .unwrap_err();
    assert!(error.to_string().contains("404"), "{error:#}");
    assert_eq!(questions(&node), ["1"]);
}

/// Reading ahead changes only how the blocks come. None of them is taken without its own check.
#[test]
fn a_foreign_block_among_many_is_refused() {
    let ((mut proofs, genesis), (foreign, _)) = (chain(8, 1), chain(8, 7));
    proofs[5] = foreign[5].clone();
    let node = Node::new(proofs, []);
    let mut walk = certificates(node.client(), SCOPE, 8);
    let mut verifier = genesis;
    let error = origin::certified_tip(&mut verifier, None, 8, |at| walk.read(at)).unwrap_err();
    assert!(error.to_string().contains("block 6"), "{error:#}");
    assert_eq!(verifier.authenticated_height(), Some(5));
}

#[test]
fn a_question_has_at_most_64_blocks_and_ends_with_the_walk() {
    let proof = chain(1, 1).0.remove(0);
    let mut asked = Vec::new();
    let mut walk = Certificates::new(200, |from: NonZeroU64, to: NonZeroU64| {
        asked.push((from.get(), to.get()));
        let blocks = usize::try_from(to.get() - from.get() + 1)?;
        Ok(vec![proof.clone(); blocks])
    });
    for at in 1..=200 {
        walk.read(height(at)).unwrap();
    }
    drop(walk);
    assert_eq!(asked, [(1, 1), (2, 65), (66, 129), (130, 193), (194, 200)]);
}

/// An answer renews the patience, but not without end. What was checked until then is not lost,
/// see `checked_blocks`.
#[test]
fn a_walk_over_a_node_that_is_always_busy_ends() {
    let proof = chain(1, 1).0.remove(0);
    let mut asked = 0;
    let mut walk = Certificates::new(u64::MAX, |from: NonZeroU64, to: NonZeroU64| {
        asked += 1;
        if asked % 2 == 1 {
            return Err(refused(StatusCode::INTERNAL_SERVER_ERROR));
        }
        let blocks = usize::try_from(to.get() - from.get() + 1)?;
        Ok(vec![proof.clone(); blocks])
    });
    walk.patience = Patience {
        whole: Duration::from_secs(4),
        ..patience(Duration::from_secs(1))
    };
    let error = (1..).find_map(|at| walk.read(height(at)).err()).unwrap();
    assert!(error.is::<Busy>(), "{error:#}");
    drop(walk);
    assert!((20..=42).contains(&asked), "{asked}");
}

#[test]
fn only_a_node_on_this_computer_is_asked_without_a_break() {
    let pace = |node: &str| Pace::of(&node.parse().unwrap()).0.is_some();
    for node in [
        "http://localhost:8080/",
        "http://127.0.0.1:8080/",
        "http://[::1]/",
    ] {
        assert!(!pace(node), "{node}");
    }
    for node in [
        "https://node.invalid/",
        "https://localhost.node.invalid/",
        "http://192.168.0.1:8080/",
    ] {
        assert!(pace(node), "{node}");
    }
}

/// The walks of one command follow each other, and the last blocks do not wait for a turn.
#[test]
fn all_walks_of_a_command_keep_one_pace() {
    let proof = chain(1, 1).0.remove(0);
    let turn = turn();
    let mut asked = Vec::new();
    for end in [129, 65, 70] {
        let mut walk = Certificates::new(end, |from: NonZeroU64, to: NonZeroU64| {
            let blocks = to.get() - from.get() + 1;
            asked.push(((TEST_CLOCK.now)(), blocks));
            Ok(vec![proof.clone(); usize::try_from(blocks)?])
        });
        walk.pace = Pace(Some(turn));
        walk.patience = patience(PATIENCE);
        for at in 1..=end {
            walk.read(height(at)).unwrap();
        }
    }
    let blocks: Vec<_> = asked.iter().map(|(_, blocks)| *blocks).collect();
    assert_eq!(blocks, [1, 64, 64, 1, 64, 1, 64, 1, 1, 1, 1, 1]);
    asked.retain(|(_, blocks)| *blocks > 1);
    for two in asked.windows(2) {
        let between = two[1].0 - two[0].0;
        assert!((PACE..=PACE + PACE / 10).contains(&between), "{between:?}");
    }
    // After a break they come together.
    (TEST_CLOCK.sleep)(2 * PACE);
    assert!(Pace(Some(turn)).is_free(TEST_CLOCK));
}

/// An example of a web server that limits the questions for many blocks. It answers those above
/// the limits with 429 at once.
struct Door {
    /// When each question that got through came, and whose it was.
    through: Vec<(Duration, usize)>,
    open: Vec<usize>,
}

impl Door {
    /// Of one caller 30 in a minute and two at a time, and one in a second of all together.
    fn lets_in(&mut self, caller: usize) -> bool {
        let now = ME.with_borrow(Person::now);
        let since = |span: u64, whose: Option<usize>| {
            let span = Duration::from_secs(span);
            let recent = self
                .through
                .iter()
                .filter(|(at, who)| now < *at + span && whose.is_none_or(|whose| whose == *who));
            recent.count()
        };
        let free = since(60, Some(caller)) < 30 && since(1, None) == 0 && self.open[caller] < 2;
        if free {
            self.through.push((now, caller));
            self.open[caller] += 1;
        }
        free
    }
}

/// Walk over `end` blocks behind `door`. Return the blocks of each question that was answered and
/// of each that was refused, and the time at the end.
fn walk_behind(
    door: &Mutex<Door>,
    caller: usize,
    proof: &SumeragiFinalityProof,
    end: u64,
) -> Result<(Vec<u64>, Vec<u64>, Duration)> {
    let (mut answered, mut busy) = (Vec::new(), Vec::new());
    let mut walk = Certificates::new(end, |from: NonZeroU64, to: NonZeroU64| {
        let blocks = to.get() - from.get() + 1;
        let many = blocks > 1;
        if many && !door.lock().unwrap().lets_in(caller) {
            busy.push(blocks);
            (TEST_CLOCK.sleep)(Duration::from_millis(100));
            return Err(refused(StatusCode::TOO_MANY_REQUESTS));
        }
        (TEST_CLOCK.sleep)(Duration::from_millis(if many { 900 } else { 100 }));
        if many {
            door.lock().unwrap().open[caller] -= 1;
        }
        answered.push(blocks);
        Ok(vec![proof.clone(); usize::try_from(blocks)?])
    });
    walk.pace = Pace(Some(turn()));
    walk.patience = patience(PATIENCE);
    for at in 1..=end {
        walk.read(height(at))?;
    }
    drop(walk);
    Ok((answered, busy, ME.with_borrow(Person::now)))
}

/// Two people, or two commands of one of them, catch up 10,000 blocks at the same time.
#[test]
fn walks_that_share_a_busy_node_all_arrive() {
    const END: u64 = 10_000;
    let proof = &chain(1, 1).0.remove(0);
    // One block, and then as few questions as there can be.
    let mut expected = vec![1];
    expected.extend([MOST_BLOCKS; 156]);
    expected.push(15);
    assert_eq!(expected.iter().sum::<u64>(), END);
    for (callers, most) in [(vec![0], 350), (vec![0, 1], 720), (vec![0, 0], 720)] {
        let door = &Mutex::new(Door {
            through: Vec::new(),
            open: vec![0; 2],
        });
        let time = Time::of(callers.len());
        let walks: Vec<_> = std::thread::scope(|scope| {
            let begin = |(number, caller): (usize, usize)| {
                let time = Arc::clone(&time);
                scope.spawn(move || {
                    ME.set(Person { time, number });
                    // From here on the one goes on whose clock is behind.
                    (TEST_CLOCK.sleep)(Duration::ZERO);
                    walk_behind(door, caller, proof, END)
                })
            };
            #[expect(
                clippy::needless_collect,
                reason = "every walk must run before the first one is waited for"
            )]
            let walks: Vec<_> = callers.iter().copied().enumerate().map(begin).collect();
            walks.into_iter().map(|walk| walk.join().unwrap()).collect()
        });
        for walk in walks {
            let (answered, busy, end) = walk.unwrap();
            // After a 429 the same question comes again, never a shorter one or single blocks.
            assert_eq!(answered, expected);
            assert!(busy.iter().all(|blocks| expected[1..].contains(blocks)));
            assert!(end <= Duration::from_secs(most), "{callers:?}: {end:?}");
            // At its pace one command alone never comes to a limit.
            assert!(callers.len() > 1 || busy.is_empty(), "{}", busy.len());
        }
    }
}
