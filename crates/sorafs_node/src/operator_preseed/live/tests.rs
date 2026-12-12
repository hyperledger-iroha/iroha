//! Exercise the signed client against an open operator store, including response loss.

use super::*;
use crate::operator_preseed::{
    ingest::tests::sign,
    tests::{CAPACITY, fixture_manifest, ingest_fixture, receipt, retain_receipt, test_store},
    validate_operator_preseed_store_receipts,
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::account::AccountId;
use sorafs_manifest::operator_preseed::{
    OperatorPreseedArtifactReceiptV1, OperatorPreseedFileV1,
    live::{LivePreseedPayload, submit_session},
};
use std::{fs, io::Write, os::unix::fs::PermissionsExt, thread};

const PEER: &str = "host-peer";
const NETWORK: &str = "host-network";
const PAYLOAD: &[u8] = b"replacement application";

struct Host {
    backend: StorageBackend,
    key: KeyPair,
    validator: String,
    manifest: Vec<u8>,
    expected: OperatorPreseedSessionReceiptV1,
    _temp: tempfile::TempDir,
}

impl Host {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let backend = test_store(&temp);
        fs::set_permissions(backend.root_dir(), fs::Permissions::from_mode(0o700)).unwrap();
        let key = KeyPair::from_seed(vec![0x44; 32], Algorithm::Ed25519);
        let validator = AccountId::new(key.public_key().clone()).to_string();
        let seed = ingest_fixture(&backend, b"trusted guest");
        let mut initial = receipt(backend.root_dir(), PEER, CAPACITY, vec![seed]);
        initial.targets[0]
            .validator_account_id
            .clone_from(&validator);
        retain_receipt(backend.root_dir(), &initial);
        let (plan, unsigned) = fixture_manifest(PAYLOAD);
        let manifest = sign(unsigned);
        let mut expected = initial;
        expected.artifacts = vec![OperatorPreseedArtifactReceiptV1 {
            manifest_digest_blake3: blake3::hash(&manifest).to_hex().to_string(),
            payload_digest_blake3: plan.payload_digest.to_hex().to_string(),
            content_length: plan.content_length,
            store_count: 1,
        }];
        Self {
            backend,
            key,
            validator,
            manifest,
            expected,
            _temp: temp,
        }
    }

    fn qualified(&self) -> BTreeSet<[u8; 32]> {
        validate_operator_preseed_store_receipts(&self.backend, CAPACITY, &self.validator, PEER)
            .unwrap()
    }

    fn submit(
        &self,
        mut stream: UnixStream,
        expected: &OperatorPreseedSessionReceiptV1,
        key: &KeyPair,
    ) -> Result<OperatorPreseedSessionReceiptV1, String> {
        submit_session(
            &mut stream,
            NETWORK,
            key,
            expected,
            &[LivePreseedPayload {
                manifest: &self.manifest,
                payload: PAYLOAD,
                files: vec![OperatorPreseedFileV1 {
                    path: vec![],
                    size: PAYLOAD.len() as u64,
                }],
            }],
            Instant::now() + Duration::from_secs(10),
        )
    }

    fn serve(
        &self,
        mut stream: UnixStream,
        publish: impl FnOnce(BTreeSet<[u8; 32]>) -> Result<(), String>,
    ) -> Result<(), String> {
        serve_session(
            &mut stream,
            &self.backend,
            NETWORK,
            &self.validator,
            PEER,
            CAPACITY,
            10_000,
            publish,
            || false,
        )
    }
}

#[test]
fn live_upload_keeps_ownership_and_retries_a_lost_publication_before_ack() {
    let host = Host::new();
    assert_eq!(host.qualified().len(), 1);
    let bytes = PAYLOAD.len() as u64;
    assert!(preflight_space(&host.backend, &host.expected, 2 * bytes - 1).is_err());
    preflight_space(&host.backend, &host.expected, 2 * bytes).unwrap();
    for fail_publish in [true, false] {
        let (server, client) = UnixStream::pair().unwrap();
        thread::scope(|scope| {
            let sender = scope.spawn(|| host.submit(client, &host.expected, &host.key));
            let outcome = host.serve(server, |digests| {
                assert_eq!(digests.len(), 2);
                assert_eq!(digests, host.qualified());
                assert!(digests.contains(blake3::hash(&host.manifest).as_bytes()));
                assert!(StorageBackend::new(host.backend.storage_config().clone()).is_err());
                if fail_publish {
                    Err("publication stopped".into())
                } else {
                    Ok(())
                }
            });
            let reply = sender.join().unwrap();
            if fail_publish {
                assert_eq!(outcome.unwrap_err(), "publication stopped");
                assert!(reply.is_err());
            } else {
                outcome.unwrap();
                assert_eq!(reply.unwrap(), host.expected);
            }
        });
        assert_eq!(host.backend.manifest_count(), 2);
        assert_eq!(host.qualified().len(), 2);
        preflight_space(&host.backend, &host.expected, bytes).unwrap();
        assert!(preflight_space(&host.backend, &host.expected, bytes - 1).is_err());
    }
}

#[test]
fn live_upload_rejects_the_wrong_signer_peer_store_or_capacity_before_transfer() {
    let host = Host::new();
    let other = KeyPair::from_seed(vec![9; 32], Algorithm::Ed25519);
    for field in ["key", "validator", "peer", "root", "capacity"] {
        let mut expected = host.expected.clone();
        let mut key = &host.key;
        match field {
            "key" => key = &other,
            "validator" => expected.targets[0].validator_account_id.push('x'),
            "peer" => expected.targets[0].peer_id.push('x'),
            "root" => expected.targets[0].store_root.push('x'),
            _ => expected.max_capacity_bytes += 1,
        }
        let (server, client) = UnixStream::pair().unwrap();
        thread::scope(|scope| {
            let sender = scope.spawn(|| host.submit(client, &expected, key));
            let error = host
                .serve(server, |_| panic!("published a misbound batch"))
                .unwrap_err();
            assert!(
                error.contains(if field == "key" {
                    "key mismatch"
                } else {
                    "destination"
                }),
                "{field}: {error}"
            );
            assert!(sender.join().unwrap().is_err());
        });
        assert_eq!(host.backend.manifest_count(), 1);
    }
}

#[test]
fn live_upload_refuses_changed_truncated_or_extra_bytes_before_writing() {
    let host = Host::new();
    for fault in ["manifest", "payload", "truncated", "trailing"] {
        let (server, mut relay) = UnixStream::pair().unwrap();
        let (mut proxy, client) = UnixStream::pair().unwrap();
        thread::scope(|scope| {
            let sender = scope.spawn(|| host.submit(client, &host.expected, &host.key));
            let receiver =
                scope.spawn(|| host.serve(server, |_| panic!("published corrupted input")));
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut from = LivePreseedChannel::new(&mut proxy, deadline, &|| false);
            let mut to = LivePreseedChannel::new(&mut relay, deadline, &|| false);
            from.send(&to.receive::<[u8; 32]>().unwrap()).unwrap();
            to.send(&from.receive::<LivePreseedRequestV1>().unwrap())
                .unwrap();
            from.send(&to.receive::<[u8; 32]>().unwrap()).unwrap();
            let mut body = vec![];
            from.read_to_end(&mut body).unwrap();
            match fault {
                "manifest" => body[4] ^= 1,
                "payload" => *body.last_mut().unwrap() ^= 1,
                "truncated" => {
                    body.pop();
                }
                _ => body.push(0),
            }
            to.write_all(&body).unwrap();
            // An invalid manifest can already have caused the server to close.
            // Drop the relay to signal EOF without requiring a connected peer.
            drop(relay);
            let message = receiver.join().unwrap().unwrap_err();
            assert!(
                message.contains(match fault {
                    "manifest" => "manifest differs",
                    "payload" => "payload differs",
                    "truncated" => "truncated",
                    _ => "trailing bytes",
                }),
                "{fault}: {message}"
            );
            drop(proxy);
            assert!(sender.join().unwrap().is_err());
        });
        assert_eq!(host.backend.manifest_count(), 1);
        assert_eq!(host.qualified().len(), 1);
    }
}
