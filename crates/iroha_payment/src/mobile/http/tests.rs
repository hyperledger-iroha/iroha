//! Loopback tests for the payment transport, dispatch and receipt probes.

use super::*;
use crate::compatibility::signed_transaction_schema_hash_hex;
use http::Request;
use iroha_data_model::DATA_MODEL_VERSION;
use tokio::{
    io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};

pub(in crate::mobile) fn compatible_capabilities_body() -> String {
    let schema = signed_transaction_schema_hash_hex();
    format!(
        r#"{{"data_model_version":{DATA_MODEL_VERSION},"signed_transaction_schema_hash_hex":"{schema}"}}"#
    )
}

/// Keep requests on the wire so tests can count actual transmissions, not builder invocations.
pub(in crate::mobile) async fn serve(
    responses: Vec<Response<Vec<u8>>>,
) -> (Url, JoinHandle<Vec<Request<Vec<u8>>>>) {
    let replies = responses
        .into_iter()
        .map(|mut response| {
            let length = response.body().len();
            response
                .headers_mut()
                .insert(header::CONTENT_LENGTH, length.into());
            response
                .headers_mut()
                .insert(header::CONNECTION, HeaderValue::from_static("close"));
            let mut reply = format!("HTTP/1.1 {}\r\n", response.status()).into_bytes();
            for (name, value) in response.headers() {
                reply.extend_from_slice(name.as_str().as_bytes());
                reply.extend_from_slice(b": ");
                reply.extend_from_slice(value.as_bytes());
                reply.extend_from_slice(b"\r\n");
            }
            reply.extend_from_slice(b"\r\n");
            reply.extend_from_slice(response.body());
            reply
        })
        .collect();
    serve_raw(replies).await
}

async fn serve_raw(replies: Vec<Vec<u8>>) -> (Url, JoinHandle<Vec<Request<Vec<u8>>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let task = tokio::spawn(async move {
        let mut requests = Vec::new();
        for reply in replies {
            let (mut stream, _) = tokio::time::timeout(Duration::from_secs(10), listener.accept())
                .await
                .expect("expected an HTTP request")
                .unwrap();
            requests.push(read_request(&mut stream).await);
            stream.write_all(&reply).await.unwrap();
        }
        requests
    });
    (base, task)
}

async fn read_request(stream: &mut TcpStream) -> Request<Vec<u8>> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await.unwrap();
    let mut parts = line.split_ascii_whitespace();
    let mut request = Request::builder()
        .method(parts.next().unwrap())
        .uri(parts.next().unwrap());
    loop {
        line.clear();
        assert!(reader.read_line(&mut line).await.unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        let (name, value) = line.split_once(':').unwrap();
        request = request.header(name, value.trim());
    }
    let length = request
        .headers_ref()
        .unwrap()
        .get(header::CONTENT_LENGTH)
        .map_or(0, |value| value.to_str().unwrap().parse::<usize>().unwrap());
    let mut body = vec![0; length];
    reader.read_exact(&mut body).await.unwrap();
    request.body(body).unwrap()
}

fn json_response(body: String) -> Response<Vec<u8>> {
    Response::builder()
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .body(body.into_bytes())
        .unwrap()
}

#[test]
fn android_trust_bundle_builds_a_rustls_client_without_a_jvm() {
    let roots = android_roots().expect("valid DER trust anchors");
    assert!(!roots.is_empty());
    assert_eq!(roots.len(), webpki_root_certs::TLS_SERVER_ROOT_CERTS.len());
    reqwest::Client::builder()
        .tls_backend_rustls()
        .tls_certs_only(roots)
        .build()
        .expect("valid rustls root store");
}

#[test]
fn endpoint_and_token_are_validated_without_exposing_runtime_inputs() {
    // Debug may include paths from an error backtrace. Check for the actual
    // input marker so a path containing the word "private" cannot mask a leak.
    const MARKER: &str = "endpoint-secret-7841";
    for url in [
        format!("file:///{MARKER}"),
        format!("https://{MARKER}@host/"),
        format!("https://name:{MARKER}@host/"),
        format!("https://host/?api={MARKER}"),
        format!("https://host/#{MARKER}"),
    ] {
        let error = PaymentHttp::new(url.parse().unwrap(), None).unwrap_err();
        assert!(!format!("{error:?}").contains(MARKER));
        assert!(!error.to_string().contains(MARKER));
    }
    let url: Url = "https://host/private".parse().unwrap();
    for invalid in ["", " bad", "bad ", "secret\r\nx: injected"] {
        let result = PaymentHttp::new(url.clone(), Some(Zeroizing::new(invalid.to_owned())));
        assert!(result.is_err());
    }
    let http = PaymentHttp::new(url, Some(Zeroizing::new("private-token".into()))).unwrap();
    assert!(!format!("{http:?}").contains("private"));
    let request = http
        .request(Method::GET, "/v1/query")
        .unwrap()
        .build()
        .unwrap();
    assert!(request.headers()[API_TOKEN].is_sensitive());
    assert!(!format!("{:?}", request.headers()).contains("private-token"));
    assert_eq!(request.timeout(), Some(&DEFAULT_TORII_REQUEST_TIMEOUT));
}

#[test]
fn provider_prefix_and_query_survive_exactly_one_version_segment() {
    for path in ["/peer", "/peer/", "/peer/v1", "/peer/v1/"] {
        let url = format!("https://host{path}").parse().unwrap();
        let http = PaymentHttp::new(url, None).unwrap();
        let request = http
            .request(Method::GET, "/v1/lookup/1?value=a%20b")
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(
            request.url().as_str(),
            "https://host/peer/v1/lookup/1?value=a%20b"
        );
        assert!(!request.headers().contains_key(API_TOKEN));
        for route in [
            "/v1/../x",
            "//other",
            "/v1/%2e%2e/x",
            "/v1/https://other",
            "/v1/x#other",
        ] {
            assert!(http.request(Method::GET, route).is_err());
        }
    }
}

#[tokio::test]
async fn one_public_probe_is_shared_across_paid_calls() {
    let (url, requests) = serve(vec![json_response(compatible_capabilities_body())]).await;
    let http = PaymentHttp::new(url, Some(Zeroizing::new("listener".into()))).unwrap();
    let other = http.clone();
    let (read, send) = tokio::join!(http.ensure_compatible(false), other.ensure_compatible(true));
    read.unwrap();
    send.unwrap();
    let requests = requests.await.unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].uri().path(), "/v1/node/capabilities");
    assert_eq!(requests[0].method(), Method::GET);
    assert_eq!(requests[0].headers()[header::ACCEPT], APPLICATION_JSON);
    assert_eq!(requests[0].headers()[API_TOKEN], "listener");
    assert!(!requests[0].headers().contains_key("x-iroha-account"));
    assert!(requests[0].body().is_empty());
}

#[tokio::test]
async fn version_mismatch_blocks_reads_and_schema_mismatch_only_blocks_submission() {
    let (url, task) = serve(vec![json_response("{}".to_owned())]).await;
    let http = PaymentHttp::new(url, None).unwrap();
    for submission in [false, true] {
        let error = http.ensure_compatible(submission).await.unwrap_err();
        assert!(matches!(
            error.downcast_ref::<Incompatible>(),
            Some(Incompatible::DataModel(_))
        ));
    }
    task.await.unwrap();

    let model_only = format!(r#"{{"data_model_version":"{DATA_MODEL_VERSION}"}}"#);
    let (url, task) = serve(vec![json_response(model_only)]).await;
    let http = PaymentHttp::new(url, None).unwrap();
    http.ensure_compatible(false).await.unwrap();
    let error = http.ensure_compatible(true).await.unwrap_err();
    assert!(matches!(
        error.downcast_ref::<Incompatible>(),
        Some(Incompatible::TransactionSchema(_))
    ));
    task.await.unwrap();
}

#[tokio::test]
async fn ambiguous_media_fails_the_attempt_without_caching_a_verdict() {
    let mut ambiguous = json_response(compatible_capabilities_body());
    ambiguous.headers_mut().append(
        header::CONTENT_TYPE,
        HeaderValue::from_static(APPLICATION_JSON),
    );
    let (url, requests) = serve(vec![
        ambiguous,
        json_response(compatible_capabilities_body()),
    ])
    .await;
    let http = PaymentHttp::new(url, None).unwrap();
    let error = http.ensure_compatible(true).await.unwrap_err();
    assert!(error.downcast_ref::<Incompatible>().is_none());
    http.ensure_compatible(true).await.unwrap();
    assert_eq!(requests.await.unwrap().len(), 2);
}

#[tokio::test]
async fn advertised_and_chunked_oversize_refuse_and_an_exact_body_fits() {
    let (url, requests) = serve_raw(vec![
        b"HTTP/1.1 200 OK\r\nContent-Length: 999999\r\nConnection: close\r\n\r\n".to_vec(),
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n2\r\nab\r\n3\r\ncde\r\n0\r\n\r\n".to_vec(),
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n2\r\nab\r\n2\r\ncd\r\n0\r\n\r\n".to_vec(),
    ]).await;
    let http = PaymentHttp::new(url, None).unwrap();
    let request = || {
        http.request(Method::GET, "/v1/query")
            .unwrap()
            .build()
            .unwrap()
    };
    for expected in [999_999, 5] {
        let error = http.send(request(), 4).await.unwrap_err();
        assert!(
            matches!(error.downcast_ref::<crate::Error>(), Some(crate::Error::ResponseTooLarge {
            maximum: 4, actual: Some(actual)
        }) if *actual == expected)
        );
    }
    let response = http.send(request(), 4).await.unwrap();
    assert_eq!(response.body(), b"abcd");
    assert!(response.body().capacity() <= 4);
    assert_eq!(requests.await.unwrap().len(), 3);
}

#[tokio::test]
async fn invalid_prepared_requests_do_not_send_and_signed_posts_never_follow_redirects() {
    let redirect = Response::builder()
        .status(StatusCode::TEMPORARY_REDIRECT)
        .header(header::LOCATION, "/v1/replay")
        .body(Vec::new())
        .unwrap();
    let (url, requests) = serve(vec![redirect]).await;
    let http = PaymentHttp::new(url, Some(Zeroizing::new("original".into()))).unwrap();
    let request = || {
        http.request(Method::POST, "/v1/pipeline/transactions")
            .unwrap()
            .body("original carrier")
            .build()
            .unwrap()
    };
    assert!(http.send(request(), 0).await.is_err());
    let mut expired = request();
    *expired.timeout_mut() = Some(Duration::ZERO);
    assert!(http.send(expired, 8).await.is_err());
    let mut changed = request();
    changed.url_mut().set_path("/other");
    assert!(http.send(changed, 8).await.is_err());
    let reply = http.send(request(), 8).await.unwrap();
    assert_eq!(reply.status(), StatusCode::TEMPORARY_REDIRECT);
    let sent = requests.await.unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].body(), b"original carrier");
}
