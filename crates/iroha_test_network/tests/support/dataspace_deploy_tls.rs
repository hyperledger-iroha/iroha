//! Fixture-owned authenticated HTTPS forwards unchanged bytes to one actual validator.

use super::{Result, WrapErr as _, ensure, eyre, write_private};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::oneshot,
    task::{JoinHandle, JoinSet},
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        ServerConfig,
        pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer},
    },
};

pub(super) struct Forwarder {
    pub(super) endpoint: String,
    pub(super) certificate: PathBuf,
    shutdown: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<Result<()>>>,
}

impl Forwarder {
    pub(super) async fn start(root: &Path, origin: &str) -> Result<Self> {
        let origin: url::Url = origin.parse()?;
        ensure!(
            origin.scheme() == "http"
                && origin.host_str() == Some("127.0.0.1")
                && origin.path() == "/"
                && origin.username().is_empty()
                && origin.password().is_none()
                && origin.query().is_none()
                && origin.fragment().is_none(),
            "fixture TLS upstream must be the actual loopback validator origin"
        );
        let upstream = SocketAddr::from((
            [127, 0, 0, 1],
            origin
                .port()
                .filter(|port| *port != 0)
                .ok_or_else(|| eyre!("fixture TLS upstream omitted its native port"))?,
        ));
        let rcgen::CertifiedKey { cert, signing_key } =
            rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()])?;
        // Only the public certificate enters the CLI's child-local native root store.
        // The generated TLS private key stays in this fixture's memory.
        let certificate = root.join("parent-tls-certificate.pem");
        write_private(&certificate, cert.pem().as_bytes())?;
        let config = ServerConfig::builder_with_provider(Arc::new(
            tokio_rustls::rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.der().clone()],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(signing_key.serialize_der())),
        )?;
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let endpoint = format!("https://{}/", listener.local_addr()?);
        let (shutdown, mut stopped) = oneshot::channel();
        let task = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    _ = &mut stopped => break,
                    accepted = listener.accept() => {
                        let (socket, _) = accepted?;
                        let acceptor = acceptor.clone();
                        connections.spawn(async move {
                            tokio::time::timeout(Duration::from_secs(180), async move {
                                let mut tls = acceptor.accept(socket).await?;
                                let mut native = TcpStream::connect(upstream).await?;
                                // No route, response, authorization or proof is synthesized.
                                tokio::io::copy_bidirectional(&mut tls, &mut native).await?;
                                Ok::<_, std::io::Error>(())
                            }).await
                        });
                    }
                    Some(_) = connections.join_next(), if !connections.is_empty() => {}
                }
            }
            connections.abort_all();
            while connections.join_next().await.is_some() {}
            Ok(())
        });
        Ok(Self {
            endpoint,
            certificate,
            shutdown: Some(shutdown),
            task: Some(task),
        })
    }

    pub(super) async fn stop(mut self) -> Result<()> {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        self.task
            .take()
            .ok_or_else(|| eyre!("fixture TLS worker is absent"))?
            .await
            .wrap_err("fixture TLS worker panicked")?
    }
}

impl Drop for Forwarder {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

#[tokio::test]
async fn authenticated_parent_tls_forwards_native_bytes_and_rejects_unknown_roots() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(10), async {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        use tokio_rustls::{
            TlsConnector,
            rustls::{
                ClientConfig, RootCertStore,
                pki_types::{CertificateDer, ServerName},
            },
        };
        let root = tempfile::tempdir()?;
        let native = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let native_origin = format!("http://{}/", native.local_addr()?);
        let forwarder = Forwarder::start(root.path(), &native_origin).await?;
        let endpoint: url::Url = forwarder.endpoint.parse()?;
        let endpoint = SocketAddr::from(([127, 0, 0, 1], endpoint.port().unwrap()));
        let server_name = ServerName::try_from("127.0.0.1")?;
        let untrusted = TlsConnector::from(Arc::new(
            ClientConfig::builder_with_provider(Arc::new(
                tokio_rustls::rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()?
            .with_root_certificates(RootCertStore::empty())
            .with_no_client_auth(),
        ));
        assert!(
            untrusted
                .connect(server_name.clone(), TcpStream::connect(endpoint).await?)
                .await
                .is_err()
        );
        // A refused handshake must not reach the plaintext validator.
        assert!(
            tokio::time::timeout(Duration::from_millis(50), native.accept())
                .await
                .is_err()
        );
        let pem = std::fs::read_to_string(&forwarder.certificate)?;
        let body = pem
            .lines()
            .filter(|line| !line.starts_with("-----"))
            .collect::<String>();
        use base64::Engine as _;
        let certificate = base64::engine::general_purpose::STANDARD.decode(body)?;
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from(certificate))?;
        let trusted = TlsConnector::from(Arc::new(
            ClientConfig::builder_with_provider(Arc::new(
                tokio_rustls::rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth(),
        ));
        assert!(
            trusted
                .connect(
                    ServerName::try_from("localhost")?,
                    TcpStream::connect(endpoint).await?
                )
                .await
                .is_err()
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(50), native.accept())
                .await
                .is_err()
        );
        let response = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nproof";
        let request = b"GET /v1/sumeragi/finality HTTP/1.1\r\nHost: actual-parent\r\n\r\n";
        let native_task = tokio::spawn(async move {
            let (mut stream, _) = native.accept().await?;
            let mut received = vec![0; request.len()];
            stream.read_exact(&mut received).await?;
            assert_eq!(received, request);
            stream.write_all(response).await?;
            stream.shutdown().await?;
            Ok::<_, std::io::Error>(())
        });
        let mut client = trusted
            .connect(server_name, TcpStream::connect(endpoint).await?)
            .await?;
        client.write_all(request).await?;
        let mut received = vec![0; response.len()];
        client.read_exact(&mut received).await?;
        assert_eq!(received, response);
        native_task.await??;
        drop(client);
        forwarder.stop().await?;
        let other = tempfile::tempdir()?;
        assert!(
            Forwarder::start(other.path(), "http://localhost:8080/")
                .await
                .is_err()
        );
        assert!(
            Forwarder::start(other.path(), "https://127.0.0.1:8080/")
                .await
                .is_err()
        );
        Ok(())
    })
    .await
    .wrap_err("authenticated parent TLS regression exceeded its fixed deadline")?
}
