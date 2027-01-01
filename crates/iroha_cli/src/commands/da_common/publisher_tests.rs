//! What a publisher makes of the answers of operators and of the proxies in front of them.

use super::*;
use std::{io::Write as _, net::TcpListener, thread};

fn http_date(at: SystemTime) -> String {
    let date = OffsetDateTime::from(at).format(&Rfc2822).unwrap();
    // HTTP names the zone instead of its offset.
    date.replace("+0000", "GMT")
}

/// A publisher whose operator gives this answer to one request, and the request.
fn publisher(answer: Vec<u8>) -> (DaPublisher, thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1/da/ingest", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = Vec::new();
        while !request.windows(4).any(|end| end == b"\r\n\r\n") {
            let mut part = [0; 1024];
            let length = stream.read(&mut part).unwrap();
            assert_ne!(length, 0);
            request.extend_from_slice(&part[..length]);
        }
        // The client may stop reading a long answer.
        let _ = stream.write_all(&answer);
        String::from_utf8_lossy(&request).into_owned()
    });
    let config = crate::fallback_config();
    let operator = KeyPair::random().public_key().clone();
    let publisher = DaPublisher::new(&config, Some(&endpoint), &operator).unwrap();
    (publisher, server)
}

/// Why a submission with this answer fails.
fn refusal(head: &str, body: &[u8]) -> eyre::Report {
    let length = body.len();
    let head = format!("HTTP/1.1 {head}\r\nConnection: close\r\nContent-Length: {length}\r\n\r\n");
    let (publisher, server) = publisher([head.as_bytes(), body].concat());
    let endpoint = publisher.endpoint.clone();
    let error = publisher
        .post_ingest(&endpoint, b"{}".to_vec())
        .unwrap_err();
    assert!(server.join().unwrap().starts_with("POST /v1/da/ingest "));
    error
}

#[test]
fn the_error_page_of_a_proxy_is_short_plain_text_and_worth_a_retry() {
    let mut page = b"<h1>Bad\x1b[2J  gateway</h1>\r\n".to_vec();
    page.resize(DA_INGEST_RESPONSE_MAX_BYTES_V1 + 1, b'x');
    let error = refusal("502 Bad Gateway\r\nsora-pdp-commitment: \u{fc}", &page);
    assert!(DaIngestFailure::may_retry(&error), "{error:#}");
    assert_eq!(
        DaIngestFailure::status(&error),
        Some(StatusCode::BAD_GATEWAY)
    );
    let text = format!("{error:#}");
    assert!(text.contains("<h1>Bad [2J gateway</h1> xxx"), "{text}");
    assert!(!text.contains(char::is_control) && text.len() < 2 * 1024 + 200);
    // A final refusal stays final, whatever its size.
    let error = refusal("409 Conflict", &page);
    assert!(!DaIngestFailure::may_retry(&error));
}

#[test]
fn a_page_with_a_success_status_is_not_an_answer_of_torii() {
    for (page, reason) in [("<h1>Back  soon</h1>", "Back soon"), (" \n", "empty")] {
        let error = refusal("200 OK\r\nContent-Type: text/html", page.as_bytes());
        assert!(DaIngestFailure::may_come_from_a_proxy(&error), "{error:#}");
        assert!(!DaIngestFailure::may_retry(&error));
        assert_eq!(DaIngestFailure::status(&error), None);
        let text = format!("{error:#}");
        assert!(
            text.contains("not from Torii") && text.contains(reason),
            "{text}"
        );
    }
}

#[test]
fn a_redirect_is_named_and_can_end_by_itself() {
    let target = "https://other.example:8443/v1/da/ingest?token=secret";
    let error = refusal(&format!("307 Moved\r\nLocation: {target}"), b"");
    assert!(DaIngestFailure::may_retry(&error));
    let text = format!("{error:#}");
    assert!(
        text.contains("redirects to https://other.example:8443,") && !text.contains("secret"),
        "{text}"
    );
}

#[test]
fn a_refusal_for_a_wrong_clock_names_the_clock_and_waits_for_its_correction() {
    let hour = Duration::from_secs(3600);
    for (operator_time, direction) in [
        (SystemTime::now() - hour, "s ahead of"),
        (SystemTime::now() + hour, "s behind"),
    ] {
        let head = format!("403 Forbidden\r\nDate: {}", http_date(operator_time));
        let error = refusal(&head, b"request timestamp outside allowed skew window");
        assert!(DaIngestFailure::may_retry(&error));
        let text = format!("{error:#}");
        assert!(
            text.contains(direction) && text.contains("Correct the clock"),
            "{text}"
        );
    }
    // With the right time a 403 has another cause, which a retry does not change.
    let head = format!("403 Forbidden\r\nDate: {}", http_date(SystemTime::now()));
    let error = refusal(&head, b"not permitted");
    assert!(!DaIngestFailure::may_retry(&error));
    assert!(format!("{error:#}").contains("not permitted"));
}

#[test]
fn every_answer_of_an_operator_tells_its_time() {
    let time = http_date(SystemTime::now() - Duration::from_secs(7200));
    let answer = format!("HTTP/1.1 401 Unauthorized\r\nDate: {time}\r\nContent-Length: 0\r\n\r\n");
    let (publisher, server) = publisher(answer.into_bytes());
    let lead = publisher.clock_lead().unwrap();
    assert!((7200..7260).contains(&lead), "{lead}");
    assert!(is_wrong_clock(lead) && is_wrong_clock(-lead) && !is_wrong_clock(45));
    assert!(server.join().unwrap().starts_with("GET /health "));

    let (publisher, _server) = publisher_without_time();
    assert_eq!(publisher.clock_lead(), None);
}

fn publisher_without_time() -> (DaPublisher, thread::JoinHandle<String>) {
    publisher(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec())
}
