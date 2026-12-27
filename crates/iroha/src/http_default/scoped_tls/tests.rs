//! Exercise the same issuer and origin rules on each SDK transport path.
use super::*;
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair, KeyUsagePurpose};
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::Duration,
};

fn request(url: Url) -> TransportRequest {
    TransportRequest {
        method: Method::GET,
        url,
        headers: Vec::new(),
        body: Vec::new(),
        timeout: Some(Duration::from_secs(10)),
        max_response_bytes: 16,
        direct_loopback: false,
    }
}

#[test]
fn public_inputs_are_checked_before_opening_a_pool() {
    let root = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let origin = Url::parse("https://localhost:8443/").unwrap();
    for invalid in [&[][..], &[0x30, 0x01, 0x00], &[0; 16385]] {
        assert!(https_transport_with_root(&origin, invalid).is_err());
    }
    let der = root.cert.der().as_ref();
    assert!(https_transport_with_root(&origin, der).is_ok());
    for invalid in [
        "http://localhost/",
        "https://user@localhost/",
        "https://localhost/other",
        "https://localhost/?q",
        "https://localhost/#f",
    ] {
        assert!(https_transport_with_root(&Url::parse(invalid).unwrap(), der).is_err());
    }
}

#[tokio::test]
async fn both_paths_refuse_to_leave_the_selected_origin() {
    let root = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let origin = Url::parse("https://localhost:8443/").unwrap();
    let transport = https_transport_with_root(&origin, root.cert.der()).unwrap();
    let isolated = transport.isolated_ballot_transport().unwrap();
    assert!(!Arc::ptr_eq(&transport, &isolated));
    let mut direct = request(origin.clone());
    direct.direct_loopback = true;
    let mut host = request(origin);
    host.headers.push((
        http::header::HOST,
        HeaderValue::from_static("other.example"),
    ));
    for url in [
        "http://localhost:8443/",
        "https://localhost:8444/",
        "https://127.0.0.1:8443/",
        "https://user@localhost:8443/",
    ] {
        let url = Url::parse(url).unwrap();
        for error in [
            transport.send_blocking(request(url.clone())).unwrap_err(),
            isolated.send_blocking(request(url.clone())).unwrap_err(),
            transport.send(request(url)).await.unwrap_err(),
        ] {
            assert!(
                error
                    .to_string()
                    .contains("outside configured HTTPS origin")
            );
        }
    }
    assert!(transport.send(direct).await.is_err());
    assert!(transport.send_blocking(host).is_err());
}

#[test]
fn private_issuer_and_subject_are_checked_on_both_paths() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut ca = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    ca.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    let ca_key = KeyPair::generate().unwrap();
    let root = ca.self_signed(&ca_key).unwrap();
    let other = ca.self_signed(&KeyPair::generate().unwrap()).unwrap();
    let issuer = Issuer::from_params(&ca, ca_key);
    for (san, anchor, allowed) in [
        ("127.0.0.1", &root, true),
        ("127.0.0.1", &other, false),
        ("localhost", &root, false),
    ] {
        let key = KeyPair::generate().unwrap();
        let leaf = CertificateParams::new(vec![san.to_string()])
            .unwrap()
            .signed_by(&key, &issuer)
            .unwrap();
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![leaf.der().clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        )
        .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = Url::parse(&format!("https://{}/", listener.local_addr().unwrap())).unwrap();
        let transport = https_transport_with_root(&origin, anchor.der()).unwrap();
        let server = thread::spawn(move || {
            let config = Arc::new(config);
            for _ in 0..3 {
                let socket =
                    super::super::tests::accept_within(&listener, Duration::from_secs(15)).unwrap();
                let session = rustls::ServerConnection::new(config.clone()).unwrap();
                let mut tls = rustls::StreamOwned::new(session, socket);
                let mut buf = [0; 1024];
                if allowed {
                    assert!(tls.read(&mut buf).unwrap() > 0);
                    tls.write_all(b"HTTP/1.1 302 Found\r\nLocation: /elsewhere\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").unwrap();
                    tls.flush().unwrap();
                } else {
                    assert!(tls.read(&mut buf).is_err());
                }
            }
        });
        let url = origin.join("status").unwrap();
        for response in [
            transport.send_blocking(request(url.clone())),
            transport
                .isolated_ballot_transport()
                .unwrap()
                .send_blocking(request(url.clone())),
            runtime.block_on(transport.send(request(url))),
        ] {
            if allowed {
                let response = response.unwrap();
                assert_eq!(response.status(), http::StatusCode::FOUND);
                assert_eq!(response.body(), b"ok");
            } else {
                let failure = response.unwrap_err();
                assert!(
                    format!("{failure:?}")
                        .to_lowercase()
                        .contains("certificate"),
                    "{failure:?}"
                );
            }
        }
        server.join().unwrap();
    }
}
