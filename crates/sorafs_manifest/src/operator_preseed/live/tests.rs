//! Signature, framing and deadline checks for the private live upload protocol.

use super::*;
use crate::operator_preseed::{OperatorPreseedArtifactReceiptV1, OperatorPreseedTargetReceiptV1};
use iroha_crypto::Algorithm;

fn inventory() -> Inventory {
    Inventory {
        network_id: "test-network".into(),
        receipt: OperatorPreseedSessionReceiptV1 {
            schema_version: 1,
            status: "ready".into(),
            mode: "ingest".into(),
            max_capacity_bytes: 3,
            targets: vec![OperatorPreseedTargetReceiptV1 {
                validator_account_id: "validator".into(),
                peer_id: "local-peer".into(),
                store_root: "/private/store".into(),
            }],
            artifacts: vec![OperatorPreseedArtifactReceiptV1 {
                manifest_digest_blake3: blake3::hash(b"manifest").to_hex().to_string(),
                payload_digest_blake3: blake3::hash(b"abc").to_hex().to_string(),
                content_length: 3,
                store_count: 1,
            }],
        },
        files: vec![vec![OperatorPreseedFileV1 {
            path: vec![],
            size: 3,
        }]],
    }
}

#[test]
fn live_authorization_binds_challenge_network_host_and_inventory() {
    let key = KeyPair::from_seed(vec![5; 32], Algorithm::Ed25519);
    let other = KeyPair::from_seed(vec![6; 32], Algorithm::Ed25519);
    let nonce = [7; 32];
    let request = || LivePreseedRequestV1::signed(inventory(), &nonce, &key).unwrap();
    let is_validator = |signer: &PublicKey| signer == key.public_key();
    let check =
        |request: LivePreseedRequestV1| request.verify(&nonce, "test-network", is_validator);
    let wire = json::to_vec(&request()).unwrap();
    let (receipt, files) = check(json::from_slice(&wire).unwrap()).unwrap();
    assert_eq!(receipt, inventory().receipt);
    assert_eq!(files, inventory().files);
    assert!(
        request()
            .verify(&[8; 32], "test-network", is_validator)
            .is_err()
    );
    assert!(
        request()
            .verify(&nonce, "another-network", is_validator)
            .is_err()
    );
    let other_key = other.public_key();
    assert!(
        request()
            .verify(&nonce, "test-network", |signer| signer == other_key)
            .is_err()
    );
    let mut forged = LivePreseedRequestV1::signed(inventory(), &nonce, &other).unwrap();
    forged.signer = key.public_key().clone();
    assert!(
        check(forged)
            .unwrap_err()
            .contains("invalid live preseed signature")
    );
    let mut changed = request();
    changed.inventory.receipt.targets[0].peer_id = "other".into();
    assert!(check(changed).is_err());
    let mut changed = request();
    changed.inventory.files[0][0].path.push("other".into());
    assert!(check(changed).is_err());
    let mut changed = request();
    changed.inventory.receipt.artifacts[0].payload_digest_blake3 = "fe".repeat(32);
    assert!(check(changed).is_err());
}

#[test]
fn live_inventory_rejects_excess_bytes_wrong_mode_and_inconsistent_files() {
    let mut inv = inventory();
    inv.receipt.max_capacity_bytes = 2;
    assert!(inv.validate().is_err());
    let mut inv = inventory();
    inv.receipt.mode = "verify_only".into();
    assert!(inv.validate().is_err());
    let mut inv = inventory();
    inv.files[0][0].size = 4;
    assert!(inv.validate().is_err());
    inv.files[0].push(OperatorPreseedFileV1 {
        path: vec![],
        size: u64::MAX,
    });
    assert!(inv.validate().is_err());
    inv.files.clear();
    assert!(inv.validate().is_err());

    let mut inv = inventory();
    let mut second = inv.receipt.artifacts[0].clone();
    second.manifest_digest_blake3 = "ff".repeat(32);
    inv.receipt.artifacts.push(second);
    inv.files.push(inv.files[0].clone());
    assert!(inv.validate().is_err());
    inv.receipt.max_capacity_bytes = 6;
    inv.validate().unwrap();
    inv.receipt.artifacts.reverse();
    assert!(inv.validate().is_err());
}

#[test]
fn live_control_frames_require_exact_canonical_bytes_and_eof() {
    let (mut tx, mut rx) = UnixStream::pair().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut channel = LivePreseedChannel::new(&mut rx, deadline, &|| false);
    tx.write_all(&0u32.to_be_bytes()).unwrap();
    assert!(channel.read_frame(16).is_err());
    tx.write_all(&u32::MAX.to_be_bytes()).unwrap();
    assert!(channel.receive::<u32>().is_err());
    let mut sender = LivePreseedChannel::new(&mut tx, deadline, &|| false);
    assert!(sender.write_frame(b"", 1).is_err());
    assert!(sender.write_frame(b"12", 1).is_err());
    sender.write_frame(b"1 ", 2).unwrap();
    assert!(channel.receive::<u32>().is_err());
    sender.send(&inventory().receipt).unwrap();
    sender.flush().unwrap();
    assert_eq!(
        channel
            .receive::<OperatorPreseedSessionReceiptV1>()
            .unwrap(),
        inventory().receipt
    );
    tx.write_all(b"x").unwrap();
    assert!(channel.require_eof().is_err());
    tx.write_all(&8u32.to_be_bytes()).unwrap();
    tx.write_all(b"short").unwrap();
    tx.shutdown(Shutdown::Write).unwrap();
    assert!(channel.read_frame(8).is_err());
    channel.require_eof().unwrap();
}

#[test]
fn live_channel_aborts_both_directions_at_deadline_or_shutdown() {
    let (_tx, mut rx) = UnixStream::pair().unwrap();
    let mut channel = LivePreseedChannel::new(&mut rx, Instant::now(), &|| false);
    assert_eq!(
        channel.read(&mut [0]).unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
    assert_eq!(
        channel.write(b"x").unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
    let mut channel =
        LivePreseedChannel::new(&mut rx, Instant::now() + Duration::from_secs(5), &|| true);
    assert_eq!(
        channel.read(&mut [0]).unwrap_err().kind(),
        io::ErrorKind::ConnectionAborted
    );
    assert_eq!(
        channel.write(b"x").unwrap_err().kind(),
        io::ErrorKind::ConnectionAborted
    );
}

#[test]
fn live_client_refuses_changed_grant_receipt_or_post_receipt_data() {
    let key = KeyPair::from_seed(vec![5; 32], Algorithm::Ed25519);
    let inv = inventory();
    let artifacts = [LivePreseedPayload {
        manifest: b"manifest",
        payload: b"abc",
        files: inv.files[0].clone(),
    }];
    for fault in ["grant", "receipt", "trailing", "clean"] {
        let (mut server, mut client) = UnixStream::pair().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let worker = std::thread::spawn(move || {
            let mut channel = LivePreseedChannel::new(&mut server, deadline, &|| false);
            channel.send(&[7u8; 32]).unwrap();
            let request: LivePreseedRequestV1 = channel.receive().unwrap();
            if fault == "grant" {
                channel.send(&[8u8; 32]).unwrap();
                return;
            }
            channel.send(&[7u8; 32]).unwrap();
            assert_eq!(channel.read_frame(8).unwrap(), b"manifest");
            let mut payload = Vec::new();
            channel.read_to_end(&mut payload).unwrap();
            assert_eq!(payload, b"abc");
            let mut receipt = request.inventory.receipt;
            if fault == "receipt" {
                receipt.targets[0].peer_id = "other".into();
            }
            channel.send(&receipt).unwrap();
            if fault == "trailing" {
                channel.write_all(b"x").unwrap();
            }
        });
        let result = submit_session(
            &mut client,
            &inv.network_id,
            &key,
            &inv.receipt,
            &artifacts,
            deadline,
        );
        drop(client);
        worker.join().unwrap();
        assert_eq!(result.is_ok(), fault == "clean", "{fault}: {result:?}");
    }
}
