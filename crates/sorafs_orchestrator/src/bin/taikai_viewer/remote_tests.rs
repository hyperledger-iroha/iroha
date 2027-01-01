//! Playback from local operators that lose, damage, delay or refuse data.

use super::super::{
    hls, live, playback, run_with_args,
    tests::{canonical_tempdir, sample_envelope, shards_of, sign_fragment},
};
use super::{
    BROKEN, Client, Event, FIRST_PAGE, Index, Listening, Listing, OUTAGE, Outcome, PATIENCE,
    PER_COPY, Plan, QUIET, Remote, Shortage, hopeless, idle_from, in_order, next_page, poll,
    verify,
};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    da::manifest::ChunkRole,
    taikai::{
        SegmentDuration, SegmentTimestamp, TaikaiRenditionId, TaikaiSegmentEnvelopeV1,
        TaikaiStreamBindingV1, TaikaiTrackKind,
    },
};
use iroha_torii_shared::da::taikai::{
    TAIKAI_FRAGMENT_PAGE_MAX, TaikaiFragmentPageV1, TaikaiFragmentV1,
};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read as _, Write as _},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const RENDITIONS: [&str; 2] = ["hi", "lo"];

/// Storage of one operator. Tests edit it while it serves requests.
#[derive(Default)]
struct Shelf {
    fragments: BTreeMap<u64, TaikaiFragmentV1>,
    shards: BTreeMap<(u64, u32), Vec<u8>>,
    /// Delay of each shard.
    delay: Duration,
    /// Delay of each listing.
    page_delay: Duration,
    down: bool,
    /// Listings from this DA sequence on fail.
    unlisted_from: Option<u64>,
    /// List the oldest fragment again and again under rising DA sequences.
    repeats: bool,
    /// Stop answering for a while when this many shards were requested.
    outage: Option<(u32, Duration)>,
    down_until: Option<Instant>,
    /// A proxy answers 404 while this operator is away.
    proxy: bool,
    shard_requests: u32,
    page_requests: u32,
}

type Shared = Arc<Mutex<Shelf>>;

fn answer(shelf: &Shared, target: &str) -> (u16, Vec<u8>, Duration) {
    let mut shelf = shelf.lock().unwrap();
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let parts: Vec<_> = path.trim_start_matches('/').split('/').collect();
    let number = |name: &str| -> Option<u64> {
        query
            .split('&')
            .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('=')?.parse().ok())
    };
    let away = if shelf.proxy {
        (404, b"<h1>no route</h1>".to_vec(), Duration::ZERO)
    } else {
        (503, Vec::new(), Duration::ZERO)
    };
    if shelf.down || shelf.down_until.is_some_and(|end| Instant::now() < end) {
        return away;
    }
    assert_eq!(parts[..3], ["v1", "taikai", "streams"]);
    if let [_, _, _, _, "fragments", sequence, "shards", index] = parts[..] {
        let key = (sequence.parse().unwrap(), index.parse().unwrap());
        shelf.shard_requests += 1;
        if let Some((_, pause)) = shelf
            .outage
            .filter(|(after, _)| shelf.shard_requests > *after)
        {
            shelf.outage = None;
            shelf.down_until = Some(Instant::now() + pause);
            return away;
        }
        return match shelf.shards.get(&key) {
            Some(bytes) => (200, bytes.clone(), shelf.delay),
            None => (404, Vec::new(), Duration::ZERO),
        };
    }
    shelf.page_requests += 1;
    let first_retained = shelf.fragments.keys().next().copied().unwrap_or(0);
    let from = number("from").unwrap_or(0).max(first_retained);
    if shelf
        .unlisted_from
        .is_some_and(|broken| from != u64::MAX && from >= broken)
    {
        return (503, Vec::new(), Duration::ZERO);
    }
    let limit = usize::try_from(number("limit").unwrap()).unwrap();
    // Small pages also exercise paging.
    let fragments: Vec<_> = shelf
        .fragments
        .range(from..)
        .take(limit.min(3))
        .map(|(_, fragment)| fragment.clone())
        .collect();
    if shelf.repeats && from != u64::MAX {
        let mut fragment = shelf.fragments[&first_retained].clone();
        fragment.sequence = from;
        let page = TaikaiFragmentPageV1 {
            first_retained,
            head: u64::MAX,
            next: from + 1,
            fragments: vec![fragment],
        };
        let bytes = norito::encode_canonical(&page).unwrap();
        return (200, bytes, Duration::ZERO);
    }
    let page = TaikaiFragmentPageV1 {
        first_retained,
        head: shelf
            .fragments
            .keys()
            .next_back()
            .map_or(0, |last| last + 1),
        next: fragments.last().map_or(from, |last| last.sequence + 1),
        fragments,
    };
    (
        200,
        norito::encode_canonical(&page).unwrap(),
        shelf.page_delay,
    )
}

fn respond(shelf: &Shared, mut stream: TcpStream) -> std::io::Result<()> {
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte)?;
        request.push(byte[0]);
    }
    let request = String::from_utf8(request).unwrap();
    let target = request.split(' ').nth(1).unwrap();
    let (status, body, delay) = answer(shelf, target);
    thread::sleep(delay);
    let kind = if body.starts_with(b"<") {
        "text/html"
    } else {
        "application/json"
    };
    write!(
        stream,
        "HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(&body)
}

/// Serve a shelf until the test process ends.
fn serve() -> (Shared, String) {
    let shelf = Shared::default();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let shared = Arc::clone(&shelf);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let shelf = Arc::clone(&shared);
            // A viewer that stopped waiting closes the connection.
            thread::spawn(move || respond(&shelf, stream));
        }
    });
    (shelf, url)
}

fn publisher() -> (KeyPair, TaikaiStreamBindingV1) {
    let key = KeyPair::try_from_seed(vec![41; 32], Algorithm::Ed25519).unwrap();
    let stream = TaikaiStreamBindingV1::new(HashOf::from_untyped_unchecked(Hash::new(b"opening")));
    (key, stream)
}

fn payload(rendition: &str, sequence: u64) -> Vec<u8> {
    format!("{rendition}/{sequence};").repeat(400).into_bytes()
}

/// Evidence of one signed fragment.
fn verify_fixture() -> super::Evidence {
    let (_temp, directory) = canonical_tempdir();
    let (key, stream) = publisher();
    let shelf = Shared::default();
    publish(&key, stream, &[&shelf], 0);
    let args = args(&directory, &["http://127.0.0.1:1"], &key);
    let shelf = shelf.lock().unwrap();
    verify(&args.playback, &shelf.fragments[&0]).unwrap()
}

fn da_sequence(rendition: usize, sequence: u64) -> u64 {
    sequence * RENDITIONS.len() as u64 + rendition as u64
}

/// Put one media sequence of all renditions on the given shelves.
fn publish(key: &KeyPair, stream: TaikaiStreamBindingV1, shelves: &[&Shared], sequence: u64) {
    publish_lasting(key, stream, shelves, sequence, 2);
}

fn publish_lasting(
    key: &KeyPair,
    stream: TaikaiStreamBindingV1,
    shelves: &[&Shared],
    sequence: u64,
    seconds: u32,
) {
    for (index, rendition) in RENDITIONS.iter().enumerate() {
        let mut source: TaikaiSegmentEnvelopeV1 = sample_envelope(b"");
        source.rendition_id = TaikaiRenditionId::new(rendition.parse().unwrap());
        source.segment_sequence = sequence;
        source.segment_start_pts = SegmentTimestamp::new(sequence * u64::from(seconds) * 1_000_000);
        source.segment_duration = SegmentDuration::new(seconds * 1_000_000);
        source.wallclock_unix_ms = super::unix_ms();
        let da = da_sequence(index, sequence);
        let init = format!("init-{rendition}");
        let bytes = payload(rendition, sequence);
        let (request, manifest, envelope, signed) =
            sign_fragment(key, stream, &source, bytes, da, Some(init.as_bytes()));
        let fragment = TaikaiFragmentV1 {
            sequence: da,
            manifest: norito::to_bytes(&manifest).unwrap(),
            envelope: norito::to_bytes(&envelope).unwrap(),
            signing_manifest: norito::to_bytes(&signed).unwrap(),
        };
        let shards = shards_of(&request, &manifest);
        for shelf in shelves {
            let mut shelf = shelf.lock().unwrap();
            for (index, bytes) in &shards {
                shelf.shards.insert((da, *index), bytes.clone());
            }
            shelf.fragments.insert(da, fragment.clone());
        }
    }
}

fn args(directory: &Path, operators: &[&str], key: &KeyPair) -> super::ParsedArgs {
    let mut remote = Remote::default();
    for operator in operators {
        remote.add_operator(operator).unwrap();
    }
    super::ParsedArgs {
        playback: playback::Options {
            publisher: Some(key.public_key().clone()),
            stream: Some(publisher().1),
            output: Some(directory.join("hls")),
            ..playback::Options::default()
        },
        remote,
        cluster: String::new(),
        lane: String::new(),
        rebuffer_events: 0,
        pq_health: None,
        cek_receipt: None,
        cek_fetch_ms: None,
        metrics_out: Some(directory.join("metrics.prom")),
        summary_out: Some(directory.join("summary.json")),
        segments: Vec::new(),
        alerts: Vec::new(),
    }
}

fn summary(directory: &Path) -> norito::json::Value {
    norito::json::from_slice(&fs::read(directory.join("summary.json")).unwrap()).unwrap()
}

/// Check that a playlist lists exactly these fragments and that each file is genuine.
fn assert_playlist(directory: &Path, rendition: &str, sequences: std::ops::Range<u64>) -> String {
    let hls = directory.join("hls");
    let list = fs::read_to_string(hls.join(hls::track_uri(rendition))).unwrap();
    let files: Vec<_> = list.lines().filter(|line| line.ends_with(".m4s")).collect();
    assert_eq!(
        files.len() as u64,
        sequences.end - sequences.start,
        "{list}"
    );
    for (file, sequence) in files.iter().zip(sequences) {
        assert_eq!(
            fs::read(hls.join(file)).unwrap(),
            payload(rendition, sequence)
        );
    }
    let init = format!("init-{rendition}");
    let name = hls::init_uri(rendition, init.as_bytes());
    assert_eq!(fs::read(hls.join(&name)).unwrap(), init.as_bytes());
    assert!(list.contains(&name));
    list
}

/// The newest fragment that a live viewer has put into its playlist.
fn newest_played(directory: &Path) -> Option<u64> {
    let track = directory.join("hls").join(hls::track_uri(RENDITIONS[0]));
    let list = fs::read_to_string(track).ok()?;
    let first: u64 = list
        .lines()
        .find_map(|line| line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:"))?
        .parse()
        .ok()?;
    (first + list.matches("#EXTINF").count() as u64).checked_sub(1)
}

#[test]
fn live_playback_survives_operators_that_fail_lie_or_stall() {
    let (_temp, directory) = canonical_tempdir();
    let (key, stream) = publisher();
    let ((first, first_url), (second, second_url)) = (serve(), serve());
    // A viewer that joins late starts inside the stream, not at its beginning.
    for sequence in 0..12 {
        publish(&key, stream, &[&first, &second], sequence);
    }
    let viewer = {
        let mut args = args(&directory, &[&first_url, &second_url], &key);
        args.playback.live_window = std::num::NonZeroUsize::new(4);
        args.remote.exit_after_idle = Some(Duration::from_secs(4));
        thread::spawn(move || run_with_args(args).map_err(|error| error.to_string()))
    };
    for sequence in 12..24 {
        thread::sleep(Duration::from_millis(150));
        // A viewer skips media when it is eight slots behind, and a busy computer can hold it up.
        let begun = Instant::now();
        while newest_played(&directory).is_none_or(|newest| newest + 4 < sequence) {
            assert!(
                !viewer.is_finished() && begun.elapsed() < Duration::from_secs(60),
                "the viewer stopped before sequence {sequence}"
            );
            thread::sleep(Duration::from_millis(20));
        }
        match sequence {
            // Wrong bytes at one operator.
            14 => {
                publish(&key, stream, &[&first, &second], sequence);
                let mut shelf = first.lock().unwrap();
                for (_, bytes) in shelf.shards.range_mut((da_sequence(0, 14), 0)..) {
                    bytes[0] ^= 1;
                }
            }
            // One data shard is lost everywhere, so parity has to replace it. The
            // shards go first, because the viewer sees a fragment at once.
            16 => {
                let staged = Shared::default();
                publish(&key, stream, &[&staged], sequence);
                let mut staged = staged.lock().unwrap();
                staged.shards.remove(&(da_sequence(1, 16), 0)).unwrap();
                for shelf in [&first, &second] {
                    let mut shelf = shelf.lock().unwrap();
                    shelf.shards.extend(staged.shards.clone());
                    shelf.fragments.extend(staged.fragments.clone());
                }
            }
            // The operator that answered best goes away for good.
            18 => {
                publish(&key, stream, &[&first, &second], sequence);
                first.lock().unwrap().down = true;
            }
            _ => publish(&key, stream, &[&first, &second], sequence),
        }
        if sequence == 21 {
            second.lock().unwrap().delay = Duration::from_millis(300);
        }
    }
    viewer.join().unwrap().unwrap();
    for rendition in RENDITIONS {
        let list = assert_playlist(&directory, rendition, 20..24);
        assert!(list.contains("#EXT-X-MEDIA-SEQUENCE:20\n"), "{list}");
        assert!(list.ends_with("#EXT-X-ENDLIST\n") && !list.contains("#EXT-X-GAP"));
    }
    let summary = summary(&directory);
    let count = |name: &str| summary.get(name).unwrap().as_u64().unwrap();
    assert_eq!((count("gaps"), count("skipped_slots")), (0, 0));
    assert_eq!(count("fragments"), count("slots") * 2);
    assert!(count("slots") >= 12 && count("recovered_fragments") >= 1);
    assert!(count("latency_p95_ms") <= count("latency_max_ms"));
    assert_eq!(
        summary.get("operators").unwrap().as_object().unwrap().len(),
        2
    );
    let metrics = fs::read_to_string(directory.join("metrics.prom")).unwrap();
    assert!(metrics.contains("taikai_viewer_live_gaps_total 0\n"));
}

#[test]
fn a_recording_combines_operators_that_are_each_incomplete() {
    let (_temp, directory) = canonical_tempdir();
    let (key, stream) = publisher();
    let ((first, first_url), (second, second_url)) = (serve(), serve());
    for sequence in 0..5 {
        publish(&key, stream, &[&first, &second], sequence);
    }
    // Each operator misses fragments, and the stream has a ragged live edge.
    {
        let mut shelf = first.lock().unwrap();
        for sequence in [da_sequence(0, 1), da_sequence(1, 4)] {
            shelf.fragments.remove(&sequence).unwrap();
            shelf.shards.retain(|(at, _), _| *at != sequence);
        }
        let mut shelf = second.lock().unwrap();
        for sequence in [da_sequence(1, 2), da_sequence(1, 4)] {
            shelf.fragments.remove(&sequence).unwrap();
            shelf.shards.retain(|(at, _), _| *at != sequence);
        }
    }
    let record = |name: &str, urls: &[&str]| {
        let directory = directory.join(name);
        fs::create_dir(&directory).unwrap();
        let mut args = args(&directory, urls, &key);
        args.remote.recording = true;
        (run_with_args(args), directory)
    };
    let (result, both) = record("both", &[&first_url, &second_url]);
    result.unwrap();
    for rendition in RENDITIONS {
        let list = assert_playlist(&both, rendition, 0..4);
        assert!(list.contains("#EXT-X-PLAYLIST-TYPE:VOD\n") && list.ends_with("#EXT-X-ENDLIST\n"));
    }
    // One of them alone has a hole, and an incomplete recording is not written.
    let before = first.lock().unwrap().shard_requests;
    let (result, alone) = record("alone", &[&first_url]);
    let error = result.unwrap_err().to_string();
    assert!(error.contains("before sequence 2"), "{error}");
    assert!(error.contains("--allow-gaps"), "{error}");
    assert!(!alone.join("hls/master.m3u8").exists());
    // The listing shows the hole, so nothing is downloaded for it.
    assert_eq!(first.lock().unwrap().shard_requests, before);
    // Too few shards remain for one fragment.
    for shelf in [&first, &second] {
        let mut shelf = shelf.lock().unwrap();
        shelf.shards.retain(|(at, _), _| *at != da_sequence(0, 3));
    }
    let (result, lost) = record("lost", &[&first_url, &second_url]);
    let error = result.unwrap_err().to_string();
    assert!(error.contains("cannot recover `hi` sequence 3"), "{error}");
    assert!(error.contains("--allow-gaps"), "{error}");
    assert!(!lost.join("hls/master.m3u8").exists());
    // The gap can be accepted, and then nothing else is left out.
    let directory = directory.join("gaps");
    fs::create_dir(&directory).unwrap();
    let mut args = args(&directory, &[&first_url, &second_url], &key);
    args.remote.recording = true;
    args.remote.allow_gaps = true;
    run_with_args(args).unwrap();
    let list = fs::read_to_string(directory.join("hls").join(hls::track_uri("hi"))).unwrap();
    assert_eq!(list.matches("#EXTINF").count(), 5);
    assert_eq!(list.matches("#EXT-X-GAP").count(), 1);
    let summary = summary(&directory);
    let count = |name: &str| summary.get(name).unwrap().as_u64().unwrap();
    // `lo` sequence 4 was never stored anywhere.
    assert_eq!((count("gaps"), count("fragments")), (2, 8));
    assert_eq!((count("first_sequence"), count("last_sequence")), (0, 4));
}

#[test]
fn a_recording_is_never_shortened_by_an_operator_that_stops_listing() {
    let (_temp, directory) = canonical_tempdir();
    let (key, stream) = publisher();
    let ((broken, broken_url), (whole, whole_url)) = (serve(), serve());
    for sequence in 0..6 {
        publish(&key, stream, &[&broken, &whole], sequence);
    }
    broken.lock().unwrap().unlisted_from = Some(da_sequence(0, 2));
    let record = |name: &str, urls: &[&str]| {
        let directory = directory.join(name);
        fs::create_dir(&directory).unwrap();
        let mut args = args(&directory, urls, &key);
        args.remote.recording = true;
        (run_with_args(args), directory)
    };
    let (result, alone) = record("alone", &[&broken_url]);
    let error = result.unwrap_err().to_string();
    assert!(error.contains("listed to its end"), "{error}");
    assert!(!alone.join("hls/master.m3u8").exists());
    let (result, both) = record("both", &[&broken_url, &whole_url]);
    result.unwrap();
    for rendition in RENDITIONS {
        assert_playlist(&both, rendition, 0..6);
    }
}

/// Record from these operators into a new directory.
fn record(directory: &Path, name: &str, urls: &[&str]) -> (super::Result<()>, std::path::PathBuf) {
    let directory = directory.join(name);
    fs::create_dir(&directory).unwrap();
    let mut args = args(&directory, urls, &publisher().0);
    args.remote.recording = true;
    (run_with_args(args), directory)
}

#[test]
fn a_recording_starts_behind_fragments_that_expire_while_it_lists() {
    let (_temp, directory) = canonical_tempdir();
    let (key, stream) = publisher();
    let ((first, first_url), (second, second_url)) = (serve(), serve());
    for sequence in 0..6 {
        publish(&key, stream, &[&first, &second], sequence);
    }
    // Slot 0 and half of slot 1 are gone everywhere, although they were still listed.
    for shelf in [&first, &second] {
        let mut shelf = shelf.lock().unwrap();
        shelf
            .shards
            .retain(|(sequence, _), _| *sequence > da_sequence(0, 1));
    }
    let (result, saved) = record(&directory, "saved", &[&first_url, &second_url]);
    result.unwrap();
    for rendition in RENDITIONS {
        assert_playlist(&saved, rendition, 2..6);
    }
    let summary = summary(&saved);
    let count = |name: &str| summary.get(name).unwrap().as_u64().unwrap();
    assert_eq!((count("first_sequence"), count("last_sequence")), (2, 5));
    assert_eq!((count("gaps"), count("fragments")), (0, 8));
    for shelf in [&first, &second] {
        shelf.lock().unwrap().shards.clear();
    }
    let (result, _) = record(&directory, "nothing", &[&first_url, &second_url]);
    assert!(result.unwrap_err().to_string().contains("expired"));
}

#[test]
fn a_jump_that_no_recording_can_hold_is_refused_before_the_download() {
    let (_temp, directory) = canonical_tempdir();
    let (key, stream) = publisher();
    let (shelf, url) = serve();
    for sequence in [0, 1 << 20] {
        publish(&key, stream, &[&shelf], sequence);
    }
    let mut args = args(&directory, &[&url], &key);
    args.remote.recording = true;
    args.remote.allow_gaps = true;
    let error = run_with_args(args).unwrap_err().to_string();
    assert!(error.contains("too far apart"), "{error}");
    assert_eq!(shelf.lock().unwrap().shard_requests, 0);
}

#[test]
fn a_recording_waits_for_an_operator_that_restarts() {
    let (_temp, directory) = canonical_tempdir();
    let (key, stream) = publisher();
    let (shelf, url) = serve();
    for sequence in 0..6 {
        publish(&key, stream, &[&shelf], sequence);
    }
    for (name, proxy) in [("saved", false), ("proxied", true)] {
        {
            let mut shelf = shelf.lock().unwrap();
            shelf.outage = Some((5, Duration::from_secs(4)));
            shelf.shard_requests = 0;
            shelf.proxy = proxy;
        }
        let (result, saved) = record(&directory, name, &[&url]);
        result.unwrap();
        assert!(shelf.lock().unwrap().outage.is_none(), "no outage happened");
        for rendition in RENDITIONS {
            assert_playlist(&saved, rendition, 0..6);
        }
    }
}

#[test]
fn a_recording_names_an_operator_that_holds_more_but_cannot_be_listed() {
    let (_temp, directory) = canonical_tempdir();
    let (key, stream) = publisher();
    let ((broken, broken_url), (short, short_url)) = (serve(), serve());
    for sequence in 0..6 {
        publish(&key, stream, &[&broken], sequence);
        if sequence < 2 {
            publish(&key, stream, &[&short], sequence);
        }
    }
    broken.lock().unwrap().unlisted_from = Some(da_sequence(0, 3));
    let (result, saved) = record(&directory, "both", &[&broken_url, &short_url]);
    let error = result.unwrap_err().to_string();
    assert!(
        error.contains(&broken_url) && error.contains("holds more"),
        "{error}"
    );
    assert!(!saved.join("hls/master.m3u8").exists());
    // An operator without this stream does not vouch for the rest either.
    short.lock().unwrap().fragments.clear();
    let (result, _) = record(&directory, "empty", &[&broken_url, &short_url]);
    assert!(result.unwrap_err().to_string().contains("holds more"));
    // An unreachable one is reported, and the others are saved.
    broken.lock().unwrap().unlisted_from = None;
    short.lock().unwrap().down = true;
    let (result, saved) = record(&directory, "reachable", &[&broken_url, &short_url]);
    result.unwrap();
    let summary = summary(&saved);
    let missing = summary.get("operators_not_listed").unwrap();
    let missing = missing.as_array().unwrap();
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].as_str(), Some(short_url.as_str()));
}

#[cfg(unix)]
#[test]
fn a_recording_owns_its_directory_and_publishes_readable_files() {
    use std::os::unix::fs::PermissionsExt as _;

    let (_temp, directory) = canonical_tempdir();
    let (key, stream) = publisher();
    let (shelf, url) = serve();
    publish(&key, stream, &[&shelf], 0);
    let hls = directory.join("saved/hls");
    fs::create_dir_all(&hls).unwrap();
    let left = hls.join(format!(".media-hi.m4s.tmp-{}", "0a".repeat(16)));
    fs::write(&left, b"left by a killed recording").unwrap();
    let mine = hls.join(".media-hi.m4s.tmp-mine");
    fs::write(&mine, b"not ours").unwrap();
    let mut args = args(&directory.join("saved"), &[&url], &key);
    args.remote.recording = true;
    let claim = fs::File::open(&hls).unwrap();
    claim.try_lock().unwrap();
    let mut again = super::tests::args(&directory.join("saved"), &[&url], &key);
    again.remote.recording = true;
    let error = run_with_args(again).unwrap_err().to_string();
    assert!(error.contains("already writing"), "{error}");
    assert!(left.exists());
    drop(claim);
    run_with_args(args).unwrap();
    assert!(!left.exists() && mine.exists());
    let mode = |name: &str| fs::metadata(hls.join(name)).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode("master.m3u8"), 0o644);
    assert_eq!(mode(&hls::track_uri("hi")), 0o644);
}

#[test]
fn listings_that_repeat_known_fragments_slow_down() {
    let (_temp, directory) = canonical_tempdir();
    let (key, stream) = publisher();
    let (shelf, url) = serve();
    publish(&key, stream, &[&shelf], 0);
    shelf.lock().unwrap().repeats = true;
    let args = args(&directory, &[&url], &key);
    let client = Arc::new(Client::new(&args.remote, &args.playback).unwrap());
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let heads = runtime.block_on(async {
        let (sender, mut events) = tokio::sync::mpsc::channel(64);
        let task = tokio::spawn(poll(client, Arc::new(args.playback), 0, None, sender));
        tokio::time::sleep(Duration::from_secs(3)).await;
        task.abort();
        let mut heads = Vec::new();
        while let Ok(event) = events.try_recv() {
            if let Event::Head { head, .. } = event {
                heads.push(head);
            }
        }
        heads
    });
    assert_eq!(heads, [2]);
    // Without a growing pause this would be at least twelve.
    let requests = shelf.lock().unwrap().page_requests;
    assert!((3..=7).contains(&requests), "{requests}");
}

#[test]
fn listing_ends_although_an_operator_only_repeats_others() {
    let begun = Instant::now();
    let after = |seconds| begun + Duration::from_secs(seconds);
    let mut listening = Listening::new(begun);
    assert_eq!(listening.limit(), begun + QUIET);
    listening.news(after(10));
    assert_eq!(listening.limit(), after(10) + QUIET);
    // A page of copies is worth more time, and a slow drip is not.
    for _ in 0..64 {
        listening.copy();
    }
    assert_eq!(listening.limit(), after(10) + QUIET + PER_COPY * 64);
    // Once one operator is complete, not even new fragments extend the time for ever.
    listening.complete(after(20));
    listening.complete(after(90));
    listening.news(after(500));
    assert_eq!(listening.limit(), after(20 + 80) + QUIET * 4);
}

#[test]
fn a_fragment_is_given_up_only_after_a_long_outage() {
    let short = OUTAGE / 2;
    let gives_up = |waited, outages: &[Option<Duration>]| hopeless(waited, outages.iter().copied());
    assert!(!gives_up(short, &[Some(short)]));
    assert!(!gives_up(short, &[Some(OUTAGE), Some(short)]));
    assert!(!gives_up(short, &[None]));
    assert!(gives_up(OUTAGE, &[None]));
    // The next fragments of an operator that is gone do not wait all over again.
    assert!(gives_up(Duration::ZERO, &[Some(OUTAGE), None]));
}

#[test]
fn a_gone_operator_does_not_hold_up_the_rest_of_a_recording() {
    let (_temp, directory) = canonical_tempdir();
    let (key, stream) = publisher();
    let ((shelf, url), (_other, other_url)) = (serve(), serve());
    publish(&key, stream, &[&shelf], 0);
    let args = args(&directory, &[&url, &other_url], &key);
    let client = Client::new(&args.remote, &args.playback).unwrap();
    let evidence = verify(&args.playback, &shelf.lock().unwrap().fragments[&0]).unwrap();
    let mut index = Index::default();
    index.add(0, 0, evidence).unwrap();
    let located = Arc::clone(index.fragments.values().next().unwrap());
    shelf.lock().unwrap().down = true;
    client.operators[0].health().down_since = Instant::now().checked_sub(OUTAGE);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        // An hour of three tracks has thousands of fragments behind the one that waited.
        let begun = Instant::now();
        for _ in 0..200 {
            let result = client.fetch(&located).await;
            assert!(matches!(result, Err(Shortage::Unanswered)));
        }
        assert!(begun.elapsed() < Duration::from_secs(20));
        // One request from time to time finds out that the operator is back.
        shelf.lock().unwrap().down = false;
        let probed = client.operators[0].health().probed.take();
        assert!(probed.is_some());
        let fetched = client.fetch(&located).await.unwrap();
        assert_eq!(fetched.ready.payload, payload("hi", 0));
        assert!(client.operators[0].health().down_since.is_none());
    });
    // The second operator never failed, so the stream was never without an answer.
    assert!(client.operators[0].health().back_at.is_some());
    assert!(client.silent_until().is_none());
    client.operators[1].failed(Instant::now());
    assert!(client.silent_until().is_some());
}

/// Read a file of the playlist directory as soon as it satisfies `ready`.
fn wait_for(directory: &Path, name: &str, ready: impl Fn(&str) -> bool) -> String {
    let path = directory.join("hls").join(name);
    let begun = Instant::now();
    loop {
        if let Ok(text) = fs::read_to_string(&path)
            && ready(&text)
        {
            return text;
        }
        assert!(begun.elapsed() < Duration::from_secs(60), "{path:?}");
        thread::sleep(Duration::from_millis(20));
    }
}

fn fragments_in(list: &str) -> usize {
    list.lines().filter(|line| line.ends_with(".m4s")).count()
}

#[test]
fn a_stream_that_just_begins_shows_a_rendition_that_is_a_little_late() {
    let (_temp, directory) = canonical_tempdir();
    let (key, stream) = publisher();
    let (shelf, url) = serve();
    let staged = Shared::default();
    // The viewer waits 10 seconds for a second rendition of such long fragments.
    publish_lasting(&key, stream, &[&staged], 0, 8);
    let show = |rendition| {
        let da = da_sequence(rendition, 0);
        let staged = staged.lock().unwrap();
        let mut shelf = shelf.lock().unwrap();
        let shards = staged.shards.range((da, 0)..=(da, u32::MAX));
        shelf
            .shards
            .extend(shards.map(|(at, bytes)| (*at, bytes.clone())));
        shelf.fragments.insert(da, staged.fragments[&da].clone());
    };
    show(0);
    let viewer = {
        let mut args = args(&directory, &[&url], &key);
        args.remote.exit_after_idle = Some(Duration::from_secs(4));
        thread::spawn(move || run_with_args(args).map_err(|error| error.to_string()))
    };
    // The operator lists its first page, and the second rendition follows within a fragment.
    let begun = Instant::now();
    while shelf.lock().unwrap().page_requests < 2 {
        assert!(begun.elapsed() < Duration::from_secs(60));
        thread::sleep(Duration::from_millis(10));
    }
    thread::sleep(Duration::from_millis(1300));
    show(1);
    // A player reads the list of renditions once, when it opens the stream.
    let master = wait_for(&directory, "master.m3u8", |_| true);
    for rendition in RENDITIONS {
        assert!(master.contains(&hls::track_uri(rendition)), "{master}");
    }
    viewer.join().unwrap().unwrap();
    for rendition in RENDITIONS {
        assert_playlist(&directory, rendition, 0..1);
    }
}

#[test]
fn an_outage_is_not_the_end_of_a_stream() {
    let (_temp, directory) = canonical_tempdir();
    let (key, stream) = publisher();
    let (shelf, url) = serve();
    for sequence in 0..4 {
        publish(&key, stream, &[&shelf], sequence);
    }
    let viewer = {
        let mut args = args(&directory, &[&url], &key);
        args.remote.exit_after_idle = Some(Duration::from_secs(6));
        thread::spawn(move || run_with_args(args).map_err(|error| error.to_string()))
    };
    let track = hls::track_uri("hi");
    wait_for(&directory, &track, |list| fragments_in(list) == 4);
    shelf.lock().unwrap().down = true;
    thread::sleep(Duration::from_secs(9));
    let list = fs::read_to_string(directory.join("hls").join(&track)).unwrap();
    assert!(!list.contains("#EXT-X-ENDLIST"), "{list}");
    for sequence in 4..6 {
        publish(&key, stream, &[&shelf], sequence);
    }
    shelf.lock().unwrap().down = false;
    // Once the operator answers again, silence is the end of the stream.
    viewer.join().unwrap().unwrap();
    for rendition in RENDITIONS {
        let list = assert_playlist(&directory, rendition, 0..6);
        assert!(list.ends_with("#EXT-X-ENDLIST\n"), "{list}");
    }
}

#[test]
fn an_operator_that_answers_late_does_not_end_a_stream() {
    let (_temp, directory) = canonical_tempdir();
    let (key, stream) = publisher();
    let (shelf, url) = serve();
    for sequence in 0..4 {
        publish(&key, stream, &[&shelf], sequence);
    }
    let viewer = {
        let mut args = args(&directory, &[&url], &key);
        args.remote.exit_after_idle = Some(Duration::from_secs(10));
        thread::spawn(move || run_with_args(args).map_err(|error| error.to_string()))
    };
    let track = hls::track_uri("hi");
    wait_for(&directory, &track, |list| fragments_in(list) == 4);
    // The operator takes the request and says nothing. That is no failure yet.
    shelf.lock().unwrap().page_delay = Duration::from_secs(16);
    thread::sleep(Duration::from_secs(13));
    let list = fs::read_to_string(directory.join("hls").join(&track)).unwrap();
    assert!(!list.contains("#EXT-X-ENDLIST"), "{list}");
    for sequence in 4..6 {
        publish(&key, stream, &[&shelf], sequence);
    }
    shelf.lock().unwrap().page_delay = Duration::ZERO;
    viewer.join().unwrap().unwrap();
    for rendition in RENDITIONS {
        assert_playlist(&directory, rendition, 0..6);
    }
}

#[test]
fn only_the_silence_of_all_operators_postpones_the_end() {
    let (_temp, directory) = canonical_tempdir();
    let (key, _) = publisher();
    let args = args(
        &directory,
        &["http://127.0.0.1:1", "http://127.0.0.1:2"],
        &key,
    );
    let client = Client::new(&args.remote, &args.playback).unwrap();
    let [gone, other] = &client.operators[..] else {
        unreachable!()
    };
    let begun = Instant::now();
    gone.failed(begun.checked_sub(OUTAGE * 2).unwrap());
    assert!(client.silent_until().is_none());
    // With the first operator gone for good, a short outage of the other one still counts.
    other.failed(begun);
    assert!(client.silent_until().unwrap() >= begun);
    other.answered();
    let back = client.silent_until().unwrap();
    assert!(back >= begun);
    // The first one that comes back ends the silence.
    gone.answered();
    assert_eq!(client.silent_until(), Some(back));

    assert_eq!(idle_from(begun, None), begun);
    assert_eq!(idle_from(begun, begun.checked_sub(OUTAGE)), begun);
    assert_eq!(idle_from(begun, Some(begun + QUIET)), begun + QUIET);
    assert_eq!(idle_from(begun, Some(begun + OUTAGE * 2)), begun + OUTAGE);
}

#[cfg(unix)]
#[test]
fn a_failed_write_ends_playback_with_a_summary_and_can_be_continued() {
    use std::os::unix::fs::PermissionsExt as _;

    let (_temp, directory) = canonical_tempdir();
    let (key, stream) = publisher();
    let (shelf, url) = serve();
    for sequence in 0..3 {
        publish(&key, stream, &[&shelf], sequence);
    }
    let play = || {
        let mut args = args(&directory, &[&url], &key);
        args.remote.exit_after_idle = Some(Duration::from_secs(5));
        thread::spawn(move || run_with_args(args).map_err(|error| error.to_string()))
    };
    let viewer = play();
    let track = hls::track_uri("hi");
    let list = wait_for(&directory, &track, |list| fragments_in(list) == 3);
    assert!(!list.contains("#EXT-X-ENDLIST"));
    // The other files of the third slot follow. The metrics are outside that directory.
    wait_for(&directory, "../metrics.prom", |text| {
        text.contains("taikai_viewer_live_slots_total 3\n")
    });
    let output = directory.join("hls");
    let mode = |mode| fs::set_permissions(&output, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o500);
    if fs::write(output.join("probe"), b"").is_ok() {
        eprintln!("skipped: this user may write everywhere");
        mode(0o755);
        return;
    }
    publish(&key, stream, &[&shelf], 3);
    let result = viewer.join().unwrap();
    mode(0o755);
    assert!(result.is_err());
    let slots = || summary(&directory).get("slots").unwrap().as_u64();
    assert_eq!(slots(), Some(3));
    let list = fs::read_to_string(output.join(&track)).unwrap();
    assert!(!list.contains("#EXT-X-ENDLIST"), "{list}");
    play().join().unwrap().unwrap();
    assert_eq!(slots(), Some(1));
    for rendition in RENDITIONS {
        assert_playlist(&directory, rendition, 0..4);
    }
}

#[test]
fn a_data_track_is_left_out() {
    let mut evidence = verify_fixture();
    evidence.envelope.track.kind = TaikaiTrackKind::Data;
    let mut index = Index::default();
    assert!(matches!(index.add(0, 0, evidence), Ok(Listing::Unplayable)));
    assert!(index.fragments.is_empty() && index.listed().is_empty());
}

#[test]
fn parity_replaces_a_lost_shard_while_another_operator_stalls() {
    let (_temp, directory) = canonical_tempdir();
    let (key, stream) = publisher();
    let ((stalled, stalled_url), (healthy, healthy_url)) = (serve(), serve());
    publish(&key, stream, &[&stalled, &healthy], 0);
    stalled.lock().unwrap().delay = Duration::from_secs(60);
    healthy.lock().unwrap().shards.remove(&(0, 0)).unwrap();
    let args = args(&directory, &[&stalled_url, &healthy_url], &key);
    let client = Client::new(&args.remote, &args.playback).unwrap();
    let fragment = healthy.lock().unwrap().fragments[&0].clone();
    let mut index = Index::default();
    for operator in 0..2 {
        let evidence = verify(&args.playback, &fragment).unwrap();
        let listing = index.add(operator, 0, evidence).unwrap();
        assert_eq!(operator == 0, matches!(listing, Listing::New(_)));
    }
    let evidence = verify(&args.playback, &fragment).unwrap();
    assert!(matches!(index.add(1, 0, evidence), Ok(Listing::Repeated)));
    let located = Arc::clone(index.fragments.values().next().unwrap());
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let mut held = BTreeMap::new();
        let first = client.fragment(&located, &mut held).await.unwrap();
        assert!(first.supply.recovered);
        assert_eq!(first.ready.payload, payload("hi", 0));
        assert_eq!(first.supply.shards.keys().collect::<Vec<_>>(), [&1]);
        assert!(first.elapsed < PATIENCE * 10, "{:?}", first.elapsed);
        // The abandoned requests cost the stalled operator its place.
        assert!(client.operators[0].cost() > client.operators[1].cost());
        assert_eq!(client.candidate(&located, 0, &[]).unwrap().0, 1);
        assert_eq!(client.candidate(&located, 0, &[1]).unwrap().0, 0);
        assert!(client.candidate(&located, 0, &[0, 1]).is_none());
        // An operator that was never asked does not make a slow link look fast.
        client.operators[1].health().pace = Some(PATIENCE * 2);
        client.operators[0].health().pace = None;
        assert_eq!(client.patience(&located), PATIENCE * 6);
        // Neither does an outage make it look slow, although it costs the operator its place.
        for _ in 0..8 {
            client.operators[1].charge(Duration::ZERO, &Outcome::Useless(BROKEN));
        }
        assert!(client.operators[1].cost() > PATIENCE * 3);
        assert_eq!(client.patience(&located), PATIENCE * 6);
        // A fast operator that is down says nothing about the link to the others.
        client.operators[0].health().pace = Some(Duration::ZERO);
        client.operators[1].answered();
        assert_eq!(client.patience(&located), PATIENCE);
        client.operators[0].failed(Instant::now());
        assert_eq!(client.patience(&located), PATIENCE * 6);
        client.operators[1].failed(Instant::now());
        assert_eq!(client.patience(&located), PATIENCE);
        client.operators[1].answered();
        client.operators[1].charge(Duration::ZERO, &Outcome::Useful);
        assert!(client.patience(&located) < PATIENCE * 6);
    });
    runtime.shutdown_background();
}

#[test]
fn a_fragment_is_complete_when_every_stripe_has_enough_shards() {
    let chunk = |index, group_id, role| {
        let mut chunk = verify_fixture().manifest.chunks[0];
        (chunk.index, chunk.group_id, chunk.role) = (index, group_id, role);
        chunk.parity = role != ChunkRole::Data;
        chunk
    };
    let chunks = [
        chunk(0, 0, ChunkRole::Data),
        chunk(1, 0, ChunkRole::Data),
        chunk(2, 0, ChunkRole::GlobalParity),
        chunk(3, 1, ChunkRole::Data),
        chunk(4, 1, ChunkRole::GlobalParity),
        chunk(5, 0, ChunkRole::StripeParity),
    ];
    let resumed = Plan::new(&chunks, BTreeMap::from([(1, Vec::new()), (4, Vec::new())]));
    assert_eq!((resumed.queue.len(), resumed.parity.len()), (2, 2));
    let mut within = Plan::new(&chunks[..5], BTreeMap::new());
    within.replace(0);
    within.replace(1);
    // Parity of stripe 1 is not requested for stripe 0.
    assert_eq!(within.queue, [0, 1, 3, 2]);
    let mut plan = Plan::new(&chunks, BTreeMap::new());
    assert_eq!(plan.queue, [0, 1, 3]);
    plan.queue.clear();
    plan.held.extend([(0, Vec::new()), (3, Vec::new())]);
    assert!(!plan.complete());
    // Parity of another stripe does not help.
    plan.held.insert(4, Vec::new());
    assert!(!plan.complete());
    plan.replace(1);
    assert_eq!(plan.queue, [2]);
    plan.held.insert(2, Vec::new());
    assert!(plan.complete() && !plan.has_all_data());
    // Without parity of its own, the stripe needs the parity across stripes.
    plan.replace(1);
    assert_eq!(plan.queue, [2, 4, 5]);
}

#[test]
fn pages_adapt_to_the_link_before_a_recording_gives_up() {
    for millis in [1, 100, 300, 700, 1_500] {
        let fragment = Duration::from_millis(millis);
        let mut limit = FIRST_PAGE;
        for _ in 0..50 {
            let elapsed = fragment * limit;
            assert!(elapsed < QUIET, "{limit} fragments of {fragment:?}");
            limit = next_page(limit, Some(elapsed));
        }
        assert_eq!(limit == TAIKAI_FRAGMENT_PAGE_MAX, millis == 1);
    }
    assert_eq!((next_page(5, None), next_page(1, None)), (2, 1));
}

#[test]
fn a_page_must_move_forward() {
    let fragment = |sequence| TaikaiFragmentV1 {
        sequence,
        manifest: Vec::new(),
        envelope: Vec::new(),
        signing_manifest: Vec::new(),
    };
    let page = |next, sequences: &[u64]| TaikaiFragmentPageV1 {
        first_retained: 0,
        head: 9,
        next,
        fragments: sequences.iter().copied().map(fragment).collect(),
    };
    assert!(in_order(&page(5, &[]), 5, 4));
    assert!(in_order(&page(9, &[5, 7, 8]), 5, 4));
    for (next, sequences) in [
        (4, &[][..]),
        (9, &[4]),
        (9, &[6, 6]),
        (9, &[7, 6]),
        (8, &[8]),
        (9, &[5, 6, 7, 8, 8]),
    ] {
        assert!(
            !in_order(&page(next, sequences), 5, 4),
            "{next} {sequences:?}"
        );
    }
}

#[test]
fn only_the_pinned_publisher_can_add_media() {
    let (_temp, directory) = canonical_tempdir();
    let (key, stream) = publisher();
    let other = KeyPair::try_from_seed(vec![42; 32], Algorithm::Ed25519).unwrap();
    let ((honest, honest_url), (hostile, hostile_url)) = (serve(), serve());
    for sequence in 0..3 {
        publish(&key, stream, &[&honest], sequence);
        publish(&other, stream, &[&hostile], sequence);
    }
    let mut args = args(&directory, &[&hostile_url, &honest_url], &key);
    args.remote.recording = true;
    run_with_args(args).unwrap();
    for rendition in RENDITIONS {
        assert_playlist(&directory, rendition, 0..3);
    }
    let mut alone = super::tests::args(&directory.join("alone"), &[&hostile_url], &key);
    alone.remote.recording = true;
    let error = run_with_args(alone).unwrap_err().to_string();
    assert!(error.contains("no operator retains"), "{error}");
}

#[test]
fn remote_arguments_are_checked_before_any_request() {
    let mut remote = Remote::default();
    for text in [
        "ftp://example.org",
        "http://user:secret@example.org",
        "http://example.org/?a=b",
        "example.org",
    ] {
        remote.add_operator(text).unwrap_err();
    }
    remote.add_operator("http://example.org/torii").unwrap();
    remote
        .add_operator("http://example.org/torii/")
        .unwrap_err();
    assert_eq!(remote.operators[0].as_str(), "http://example.org/torii/");

    let (_temp, directory) = canonical_tempdir();
    let (key, _) = publisher();
    let url = "http://127.0.0.1:1";
    let check = |edit: &dyn Fn(&mut super::ParsedArgs)| {
        let mut args = args(&directory, &[url], &key);
        edit(&mut args);
        run_with_args(args).unwrap_err().to_string()
    };
    assert!(check(&|args| args.playback.output = None).contains("--hls-out"));
    assert!(check(&|args| args.remote.operators.clear()).contains("--operator or --segment"));
    assert!(
        check(&|args| {
            args.remote.recording = true;
            args.playback.live_window = std::num::NonZeroUsize::new(2);
        })
        .contains("--live-window")
    );
    let window = |fragments| {
        check(&|args| args.playback.live_window = std::num::NonZeroUsize::new(fragments))
    };
    assert!(window(2).contains("between 3 and 300") && window(301).contains("between 3 and 300"));
    assert!(check(&|args| args.remote.allow_gaps = true).contains("--recording"));
    assert!(
        check(&|args| args.remote.exit_after_idle = Some(Duration::from_secs(86_401)))
            .contains("86400")
    );
    // Live playback never takes over a directory with other content.
    fs::create_dir(directory.join("hls")).unwrap();
    fs::write(directory.join("hls/notes.txt"), b"mine").unwrap();
    assert!(check(&|_| {}).contains("already contains"));
    assert_eq!(live::STATE, "taikai-live.norito");
}
