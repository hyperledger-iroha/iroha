//! Loopback-only ordered QUIC streams for the three-hop private read contract.

use super::{
    DirectoryChain, Hop, PublicReadSource, ReadRelay, ReadRequest, ReplayLedgerLimits, install,
    now, plan, publication_with_endpoints,
};
use crate::{
    OrchestratorConfig, TransportPolicy,
    soranet::circuit::quic::loopback::{Leaf, Listener, outbound},
};
use futures::future::{BoxFuture, join_all};
use iroha_crypto::soranet::handshake::SORANET_QUIC_ALPN;
use quinn::{Connection, Endpoint, RecvStream, SendStream, crypto::rustls::HandshakeData};
use std::{cell::RefCell, io, num::NonZeroUsize, time::Duration};

impl Listener {
    async fn accept(&self, drains: &Drains) -> Stream {
        let connection = self.socket.accept().await.unwrap().await.unwrap();
        check_handshake(&connection, Some(&self.name));
        let streams = connection.accept_bi().await.unwrap();
        drains.track(connection, streams)
    }
}

fn check_handshake(connection: &Connection, name: Option<&str>) {
    let handshake = connection
        .handshake_data()
        .unwrap()
        .downcast::<HandshakeData>()
        .unwrap();
    assert_eq!(handshake.protocol.as_deref(), Some(SORANET_QUIC_ALPN));
    assert_eq!(handshake.server_name.as_deref(), name);
    assert!(connection.remote_address().ip().is_loopback());
    assert!(connection.max_datagram_size().is_none());
}

// Hand the circuit unmodified Quinn streams. It must consume both FINs
// itself. STOP_SENDING observed by the remote sender fails the test.
type Stream = tokio::io::Join<RecvStream, SendStream>;

#[derive(Default)]
struct Drains(RefCell<Vec<BoxFuture<'static, Connection>>>);
impl Drains {
    fn track(&self, connection: Connection, (send, recv): (SendStream, RecvStream)) -> Stream {
        assert_eq!(send.id(), recv.id());
        assert_eq!(
            send.id(),
            quinn::StreamId::new(quinn::Side::Client, quinn::Dir::Bi, 0)
        );
        assert!(!recv.is_0rtt());
        let acknowledged = send.stopped();
        self.0.borrow_mut().push(Box::pin(async move {
            // The last receiver may send its completion close before the
            // response FIN's transport ACK reaches this end.
            match acknowledged.await {
                Ok(None) => {},
                Err(quinn::StoppedError::ConnectionLost(quinn::ConnectionError::ApplicationClosed(close))) if close.error_code == 0_u32.into() => {},
                other => panic!("stream stopped early: {other:?}"),
            }
            assert!(matches!(connection.closed().await,
                quinn::ConnectionError::ApplicationClosed(close) if close.error_code == 0_u32.into() && close.reason.is_empty()
            ));
            assert_eq!(connection.stats().frame_tx.datagram, 0);
            connection
        }));
        tokio::io::join(recv, send)
    }
}

const CHUNK_RESET: u32 = 0x4348;

// Preserve the real receive path and retain the QUIC sender until the exit
// has authenticated the entire request. Copy the handshake and SCR1 out of
// the pipe without propagating FIN. The callback never produces a response,
// so the reset cannot race a successful write.
async fn reset_chunk_reply(
    chain: &DirectoryChain,
    exit: &ReadRelay<'_>,
    stream: Stream,
    expected: ReadRequest,
) {
    let (recv, mut send) = stream.into_inner();
    let (writer, mut pipe) = tokio::io::duplex(16 * 1024);
    let mut requested = false;
    let serve = chain.serve_hop(
        Hop::Exit,
        exit,
        tokio::io::join(recv, writer),
        |_| std::future::ready(Err::<Stream, _>(io::Error::other("exit dial"))),
        |request| {
            assert_eq!(request, expected);
            requested = true;
            std::future::ready(Err(io::ErrorKind::ConnectionReset.into()))
        },
    );
    let (result, copied) = tokio::join!(serve, tokio::io::copy(&mut pipe, &mut send));
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::ConnectionReset);
    assert!(requested && copied.unwrap() > 0);
    send.reset(CHUNK_RESET.into()).unwrap();
}

enum Fault {
    SubstitutedLeaf,
    ResetFirstChunk,
}

#[tokio::test]
async fn private_fetch_over_three_pinned_quic_hops_rejects_a_substituted_leaf() {
    exercise_private_fetch(Fault::SubstitutedLeaf).await;
}

#[tokio::test]
async fn private_fetch_quic_chunk_reset_aborts_and_releases_all_hop_slots() {
    exercise_private_fetch(Fault::ResetFirstChunk).await;
}

async fn exercise_private_fetch(fault: Fault) {
    tokio::time::timeout(Duration::from_secs(30), async {
        let [client, entry_out, middle_out] = std::array::from_fn(|_| outbound());
        let listeners = [1, 2, 3].map(Listener::new);
        let (head, bytes, keys) = publication_with_endpoints(now() - 60, |i, cert| {
            let listener = &listeners[usize::from(i - 1)];
            let endpoint = &mut cert.endpoints[0];
            endpoint.quic_multiaddr = listener.address();
            endpoint.tls_server_name.clone_from(&listener.name);
            endpoint.tls_spki_sha256 = listener.leaf.pin;
            if i == 3 {
                // The higher priority untagged address must not replace the
                // streaming endpoint selected for this exit.
                endpoint.priority = 1;
                let mut primary = endpoint.clone();
                primary.priority = 0;
                primary.tags.clear();
                primary.quic_multiaddr = "/dns/other.example/udp/443/quic".into();
                primary.tls_server_name = "other.example".into();
                primary.tls_spki_sha256 = [21; 32];
                cert.endpoints.insert(0, primary);
            }
        });
        let [mut entry, middle, exit] = listeners;
        assert_ne!(entry.leaf.pin, middle.leaf.pin);
        assert_ne!(entry.leaf.pin, exit.leaf.pin);
        assert_ne!(middle.leaf.pin, exit.leaf.pin);
        // A leaked permit on any hop would deny the subsequent fresh fetch.
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap();
        let nodes: Vec<_> = keys
            .iter()
            .enumerate()
            .map(|(index, key)| {
                ReadRelay::create(
                    key,
                    &path.join(format!("quic-{index}.nrt")),
                    ReplayLedgerLimits::new(64, 300_000).unwrap(),
                    NonZeroUsize::MIN,
                )
                .unwrap()
            })
            .collect();
        let chain = install(head, &bytes);
        let manager = plan(&chain).unwrap();
        let route = &manager.planned_routes()[0];
        let (car, payload) = sorafs_car::CarBuildPlan::from_files(
            (1..=2)
                .map(|byte| sorafs_car::FileEntry {
                    path: vec![format!("part-{byte}.bin")],
                    data: vec![byte; 96 * 1024],
                })
                .collect(),
        )
        .unwrap();
        assert!(car.chunks.len() > 1);
        let manifest = crate::generated_gateway_tests::payload_manifest(&payload, &car);
        let id = *manifest.digest().unwrap().as_bytes();
        let source =
            PublicReadSource::new(id, manifest.encode().unwrap(), &car, payload.to_vec()).unwrap();
        let config =
            OrchestratorConfig::default().with_transport_policy(TransportPolicy::SoranetStrict);
        if matches!(fault, Fault::SubstitutedLeaf) {
            // Even a TLS-trusted replacement for the same DNS name and port must
            // fail the signed SPKI check before an application stream is opened.
            let original = std::mem::replace(&mut entry.leaf, Leaf::new(&entry.name));
            entry
                .socket
                .set_server_config(Some(entry.leaf.server.clone()));
            let substituted = entry.leaf.connector(&client);
            let rejected = chain.fetch_private(&manager, route.id, &config, &car, id, |d| {
                entry.dial(&substituted, d)
            });
            let reject_peer = async {
                let error = match entry.socket.accept().await.unwrap().await {
                    Ok(connection) => connection.accept_bi().await.unwrap_err(),
                    Err(error) => error,
                };
                assert!(matches!(
                    error,
                    quinn::ConnectionError::ApplicationClosed(close)
                        if close.error_code == 1_u32.into() && close.reason.is_empty()
                ));
            };
            let (result, ()) = tokio::join!(rejected, reject_peer);
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
            entry.leaf = original;
            entry
                .socket
                .set_server_config(Some(entry.leaf.server.clone()));
        }

        let to_entry = entry.leaf.connector(&client);
        let to_middle = middle.leaf.connector(&entry_out);
        let to_exit = exit.leaf.connector(&middle_out);
        let mut interrupt = matches!(fault, Fault::ResetFirstChunk);
        loop {
            // Retain this sender's connection until the middle observes RESET_STREAM.
            // The only stream exempted from the normal FIN/ACK check is the reset one.
            let reset_stream = Drains::default();
            let circuits = if interrupt { 2 } else { 1 + car.chunks.len() };
            let mut dials = 0;
            let exchange = chain.fetch_private(&manager, route.id, &config, &car, id, |d| {
                dials += 1;
                assert!(dials <= circuits, "unexpected retry after chunk failure");
                assert_eq!(d.relay_id, route.entry.relay_id);
                entry.dial(&to_entry, d)
            });
            let relays = async {
                for index in 0..circuits {
                    let drains = Drains::default();
                    let reset = interrupt && index == 1;
                    let transit = |_| async { panic!("content request reached a transit hop") };
                    let first = async {
                        chain
                            .serve_hop(
                                Hop::Entry,
                                &nodes[0],
                                entry.accept(&drains).await,
                                |d| {
                                    assert_eq!(d.relay_id, route.middle.relay_id);
                                    middle.dial(&to_middle, d)
                                },
                                transit,
                            )
                            .await
                            .unwrap();
                    };
                    let second = async {
                        chain
                            .serve_hop(
                                Hop::Middle,
                                &nodes[1],
                                middle.accept(&drains).await,
                                |d| {
                                    assert_eq!(d.relay_id, route.exit.relay_id);
                                    exit.dial(&to_exit, d)
                                },
                                transit,
                            )
                            .await
                    };
                    let last = async {
                        if reset {
                            let expected = ReadRequest::Chunk {
                                manifest: id,
                                digest: car.chunks[0].digest,
                            };
                            reset_chunk_reply(
                                &chain,
                                &nodes[2],
                                exit.accept(&reset_stream).await,
                                expected,
                            )
                            .await;
                            return;
                        }
                        chain
                            .serve_hop(
                                Hop::Exit,
                                &nodes[2],
                                exit.accept(&drains).await,
                                |_| {
                                    std::future::ready(Err::<Stream, _>(io::Error::other(
                                        "exit dial",
                                    )))
                                },
                                |q| std::future::ready(source.read(q)),
                            )
                            .await
                            .unwrap();
                    };
                    let ((), middle_result, ()) = tokio::join!(first, second, last);
                    if reset {
                        let error = middle_result.unwrap_err();
                        assert_eq!(error.kind(), io::ErrorKind::ConnectionReset);
                        assert!(matches!(
                            error.get_ref().and_then(|e| e.downcast_ref::<quinn::ReadError>()),
                            Some(quinn::ReadError::Reset(code)) if *code == CHUNK_RESET.into()
                        ));
                    } else {
                        middle_result.unwrap();
                    }
                    let closed = join_all(drains.0.into_inner()).await;
                    assert_eq!(closed.len(), 3 - usize::from(reset));
                }
            };
            let (received, ()) = tokio::join!(exchange, relays);
            assert_eq!(dials, circuits);
            assert_eq!(reset_stream.0.borrow().len(), usize::from(interrupt));
            if interrupt {
                // The entry may see an ordinary FIN when the middle drops its
                // sender. A missing authenticated response still fails the read.
                assert_eq!(received.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
                interrupt = false;
            } else {
                assert_eq!(received.unwrap(), payload);
                break;
            }
        }
        let endpoints = [
            &client,
            &entry_out,
            &middle_out,
            &entry.socket,
            &middle.socket,
            &exit.socket,
        ];
        for endpoint in endpoints {
            endpoint.close(0_u32.into(), b"test complete");
        }
        join_all(endpoints.map(Endpoint::wait_idle)).await;
    })
    .await
    .expect("private QUIC fetch timed out");
}
