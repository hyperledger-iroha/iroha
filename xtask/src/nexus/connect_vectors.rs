//! Reproducible SDK inputs for the Connect handshake and bare relay frames.
//! All coins, tokens and keys here are public fixture material.

use std::{error::Error, fs, path::Path};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    NetworkId,
    account::{AccountId, address::ChainDiscriminantGuard},
};
use iroha_torii_shared::{
    connect::{
        AppPublicKey, ConnectControlV1, ConnectFrameV1, Constraints, Dir, FrameKind, Role,
        WalletCiphertext, WalletSignatureV1, encode_connect_frame_bare,
    },
    connect_sdk::{self as sdk, TokenKind},
};
use norito::json;
use soranet_pq::{
    HedgedRngSeed, MlDsaSuite, MlKemSuite, deterministic_chacha20_rng, mlkem_test_vector,
    sign_mldsa,
};
use zeroize::Zeroizing;

use super::{NexusConnectFixtureMode, sync_nexus_connect_fixture};

const SESSION: &str = "session_vectors.json";
const RELAY: &str = "relay_frames_v1.json";
const APP_COINS: [u8; 64] = [0x11; 64];
const WALLET_COINS: [u8; 32] = [0x22; 32];
const SIGNER_SEED: [u8; 32] = [0x44; 32];
const NONCE: [u8; 16] = [0x02; 16];
const APP: &str = "app-token-vector";
const WALLET: &str = "wallet-token-vector";
const MANAGEMENT: &str = "management-token-vector";
const RELAY_TOKEN: &str = "relay-token-vector";
const CLOSE_REASON: &str = "connect_transport_closed";
const CLOSE_CODE: u16 = 4002;

/// A fixture file name with its contents.
type Document = (&'static str, Vec<u8>);

/// Render both documents from a single session, without reading any captures.
fn render() -> Result<[Document; 2], Box<dyn Error>> {
    let _chain = ChainDiscriminantGuard::enter(0x02F1);
    let network_id: NetworkId =
        "hash:4141414141414141414141414141414141414141414141414141414141414141#7023".parse()?;
    let constraints = Constraints { network_id };
    let (app, shared, ciphertext) =
        mlkem_test_vector(MlKemSuite::MlKem768, &APP_COINS, &WALLET_COINS)?;
    let app_pk: AppPublicKey = app.public_key().try_into()?;
    let wallet_ct: WalletCiphertext = ciphertext.as_bytes().try_into()?;
    let sid = sdk::derive_session_id(&network_id, &app_pk, &NONCE);
    let (k_app, k_wallet) = sdk::derive_direction_keys(&shared, &sid);
    let relay_auth = sdk::relay_auth_hash(&sid, RELAY_TOKEN);

    let pair = KeyPair::try_from_seed(SIGNER_SEED.to_vec(), Algorithm::MlDsa)?;
    let public_key = pair.public_key();
    let account = AccountId::new(public_key.clone());
    let account_id = account.to_string();
    let key_frame = norito::encode_canonical(public_key)?;
    let preimage = sdk::build_approve_preimage(
        &constraints,
        &sid,
        &app_pk,
        &wallet_ct,
        &account_id,
        public_key,
        None,
        None,
        &relay_auth,
    );
    // Production ML-DSA signing hedges with OS entropy. A known-answer
    // signature needs reproducible signing coins as well as a fixed key.
    let mut rng = deterministic_chacha20_rng(
        HedgedRngSeed::from_entropy([0x33; 32]),
        b"iroha-connect|fixture|approve|v1",
    );
    let secret = Zeroizing::new(pair.private_key().try_payload()?);
    let signature = sign_mldsa(MlDsaSuite::MlDsa65, &secret, &[], &preimage, &mut rng)?;
    let sig_wallet =
        WalletSignatureV1::from_algorithm_bytes(Algorithm::MlDsa, signature.as_bytes())
            .ok_or("invalid fixture approval signature")?;
    sdk::verify_wallet_approval_signature(
        public_key,
        &constraints,
        &sid,
        &app_pk,
        &wallet_ct,
        &account_id,
        None,
        None,
        &relay_auth,
        &sig_wallet,
    )?;

    let approval = norito::json!({
        "account_private_key_seed_hex": (hex::encode(SIGNER_SEED)),
        "account_public_key_hex": (hex::encode(public_key.to_bytes().1)),
        "account_public_key_frame_hex": (hex::encode(&key_frame)),
        "account_id": (account_id.as_str()),
        "account_canonical_hex": (account.to_canonical_hex()?),
        "permissions_hash_hex": null,
        "proof_hash_hex": null,
        "constraints_hash_hex": (hex::encode(sdk::hash_constraints_current(&constraints))),
        "approve_preimage_hex": (hex::encode(&preimage)),
        "signature_algorithm": (sig_wallet.algorithm.as_static_str()),
        "signature_hex": (hex::encode(sig_wallet.bytes())),
        "wallet_ct_hex": (hex::encode(wallet_ct)),
        "wallet_ct_base64url": (URL_SAFE_NO_PAD.encode(wallet_ct)),
    });
    let tokens = norito::json!({
        "app": APP, "wallet": WALLET, "management": MANAGEMENT, "relay": RELAY_TOKEN,
    });
    let hashes = norito::json!({
        "app": (hex::encode(sdk::token_auth_hash(TokenKind::App, &sid, APP))),
        "wallet": (hex::encode(sdk::token_auth_hash(TokenKind::Wallet, &sid, WALLET))),
        "management": (hex::encode(sdk::token_auth_hash(TokenKind::Management, &sid, MANAGEMENT))),
    });
    let session = norito::json!({
        "network_id": (network_id.to_string()),
        "network_id_hex": (hex::encode(network_id.as_bytes())),
        "app_pk_hex": (hex::encode(app_pk)),
        "app_pk_base64url": (URL_SAFE_NO_PAD.encode(app_pk)),
        "nonce_hex": (hex::encode(NONCE)),
        "nonce_base64url": (URL_SAFE_NO_PAD.encode(NONCE)),
        "sid_hex": (hex::encode(sid)),
        "sid_base64url": (URL_SAFE_NO_PAD.encode(sid)),
        "tokens": tokens,
        "token_hashes": hashes,
        "relay_mac_key_hex": (hex::encode(sdk::derive_relay_mac_key(&sid, RELAY_TOKEN))),
        "relay_auth_hash_hex": (hex::encode(relay_auth)),
        "approval": approval,
        "app_sk_hex": (hex::encode(app.secret_key())),
        "app_keygen_seed_hex": (hex::encode(APP_COINS)),
        "wallet_encapsulation_coins_hex": (hex::encode(WALLET_COINS)),
        "shared_secret_hex": (hex::encode(shared.as_bytes())),
        "kem": "ml-kem-768",
        "k_app_hex": (hex::encode(k_app)),
        "k_wallet_hex": (hex::encode(k_wallet)),
    });

    let wire = |dir, control| {
        encode_connect_frame_bare(&ConnectFrameV1 {
            sid,
            dir,
            seq: 1,
            kind: FrameKind::Control(control),
        })
        .map(hex::encode)
    };
    let open = wire(
        Dir::AppToWallet,
        ConnectControlV1::Open {
            app_pk,
            app_meta: None,
            constraints,
            permissions: None,
        },
    )?;
    let approve = wire(
        Dir::WalletToApp,
        ConnectControlV1::Approve {
            wallet_ct,
            account_id: account_id.clone(),
            account_public_key: public_key.clone(),
            permissions: None,
            proof: None,
            sig_wallet,
        },
    )?;
    let close = wire(
        Dir::AppToWallet,
        ConnectControlV1::Close {
            who: Role::App,
            code: CLOSE_CODE,
            reason: CLOSE_REASON.to_owned(),
            retryable: false,
        },
    )?;
    let relay = norito::json!({
        "schema": "iroha.connect.relay-frames.v1",
        "source": "Deterministic Connect v1 interoperability vectors. Open and Approve use the key, ciphertext, session and signed approval in session_vectors.json.",
        "network_id": (network_id.to_string()),
        "open": {
            "hex": open, "sid_hex": (hex::encode(sid)), "app_pk_hex": (hex::encode(app_pk)),
            "dir": "app_to_wallet", "seq": 1,
        },
        "close": {
            "hex": close, "dir": "app_to_wallet", "seq": 1, "who": "app",
            "code": CLOSE_CODE, "reason": CLOSE_REASON, "retryable": false,
        },
        "approve": {
            "hex": approve, "sid_hex": (hex::encode(sid)), "account_id": account_id,
            "signature_hex": (hex::encode(signature.as_bytes())),
            "dir": "wallet_to_app", "seq": 1, "wallet_ct_hex": (hex::encode(wallet_ct)),
            "signature_algorithm": (Algorithm::MlDsa.as_static_str()),
        },
    });
    Ok([
        (
            SESSION,
            format!("{}\n", json::to_json_pretty(&session)?).into_bytes(),
        ),
        (
            RELAY,
            format!("{}\n", json::to_json_pretty(&relay)?).into_bytes(),
        ),
    ])
}

/// Compare files without writes or publish into the validated external staging root.
pub(super) fn sync(root: &Path, mode: NexusConnectFixtureMode) -> Result<(), Box<dyn Error>> {
    let files = render()?;
    let mut dir = root.to_path_buf();
    for part in ["fixtures", "connect"] {
        dir.push(part);
        if mode == NexusConnectFixtureMode::Write {
            match fs::create_dir(&dir) {
                Ok(()) => {}
                Err(err)
                    if err.kind() == std::io::ErrorKind::AlreadyExists
                        && fs::symlink_metadata(&dir)?.is_dir() => {}
                Err(err) => return Err(err.into()),
            }
        }
    }
    for (name, bytes) in files {
        sync_nexus_connect_fixture(&dir.join(name), &bytes, mode)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::{parse_nexus_connect_fixture_options, run_nexus_connect_fixture};
    use base64::engine::general_purpose::STANDARD;
    use iroha_torii_shared::connect::{ConnectPayloadV1, decode_connect_frame_bare};

    #[test]
    fn session_vectors_check_is_read_only_and_detects_drift_in_either_file() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().to_str().unwrap();
        let run = |mode: &str| {
            let options = parse_nexus_connect_fixture_options(
                ["--session-vectors", mode, "--output-root", root].map(str::to_owned),
            )?;
            run_nexus_connect_fixture(&options)
        };
        assert!(
            parse_nexus_connect_fixture_options(
                ["--session-vectors", "--print"].map(str::to_owned)
            )
            .is_err()
        );
        assert!(
            parse_nexus_connect_fixture_options(
                [
                    "--session-vectors",
                    "--session-vectors",
                    "--check",
                    "--output-root",
                    root
                ]
                .map(str::to_owned)
            )
            .is_err()
        );
        assert!(run("--check").is_err());
        assert!(!directory.path().join("fixtures").exists());
        run("--write").unwrap();
        run("--check").unwrap();
        assert!(
            !directory
                .path()
                .join(super::super::NEXUS_CONNECT_FIXTURE_OUTPUT)
                .exists()
        );
        let second = tempfile::tempdir().unwrap();
        sync(second.path(), NexusConnectFixtureMode::Write).unwrap();
        for name in [SESSION, RELAY] {
            let relative = Path::new("fixtures/connect").join(name);
            let file = directory.path().join(&relative);
            let original = fs::read(&file).unwrap();
            assert_eq!(original, fs::read(second.path().join(relative)).unwrap());
            let mut stale = original.clone();
            stale.push(b' ');
            fs::write(&file, &stale).unwrap();
            let error = run("--check").unwrap_err();
            assert!(error.to_string().contains(name));
            assert_eq!(fs::read(&file).unwrap(), stale);
            run("--write").unwrap();
            assert_eq!(fs::read(&file).unwrap(), original);
        }
        run("--check").unwrap();
    }

    #[test]
    fn session_vectors_bind_the_relay_approval_and_open_the_existing_signed_reply() {
        let [(_, session), (_, relay)] = render().unwrap();
        let session: json::Value = json::from_slice(&session).unwrap();
        let relay: json::Value = json::from_slice(&relay).unwrap();
        let bytes = |value: &json::Value| hex::decode(value.as_str().unwrap()).unwrap();
        let frame = |name: &str| decode_connect_frame_bare(&bytes(&relay[name]["hex"])).unwrap();
        let open = frame("open");
        let approve = frame("approve");
        let close = frame("close");
        assert_eq!(open.sid, approve.sid);
        assert_eq!(close.sid, open.sid);
        assert_eq!(open.sid.as_slice(), bytes(&session["sid_hex"]));
        assert_eq!(
            (open.dir, approve.dir, close.dir),
            (Dir::AppToWallet, Dir::WalletToApp, Dir::AppToWallet)
        );
        assert_eq!((open.seq, approve.seq, close.seq), (1, 1, 1));
        let FrameKind::Control(ConnectControlV1::Open {
            app_pk,
            constraints,
            ..
        }) = open.kind
        else {
            panic!("expected Open")
        };
        assert_eq!(
            sdk::derive_session_id(&constraints.network_id, &app_pk, &NONCE),
            open.sid
        );
        assert_eq!(
            close.kind,
            FrameKind::Control(ConnectControlV1::Close {
                who: Role::App,
                code: 4002,
                reason: "connect_transport_closed".to_owned(),
                retryable: false,
            })
        );
        let FrameKind::Control(ConnectControlV1::Approve {
            wallet_ct,
            account_id,
            account_public_key,
            permissions,
            proof,
            sig_wallet,
        }) = approve.kind
        else {
            panic!("expected Approve")
        };
        let _chain = ChainDiscriminantGuard::enter(0x02F1);
        let approval = &session["approval"];
        assert_eq!(approval["account_id"].as_str(), Some(account_id.as_str()));
        assert_eq!(
            account_public_key.to_bytes().1,
            bytes(&approval["account_public_key_hex"])
        );
        let key_frame = bytes(&approval["account_public_key_frame_hex"]);
        assert_eq!(
            key_frame,
            norito::encode_canonical(&account_public_key).unwrap()
        );
        let preimage = bytes(&approval["approve_preimage_hex"]);
        assert!(
            preimage
                .windows(key_frame.len())
                .any(|window| window == key_frame)
        );
        assert_eq!(bytes(&approval["signature_hex"]), sig_wallet.bytes());
        sig_wallet
            .signature
            .verify(&account_public_key, &preimage)
            .unwrap();
        sdk::verify_wallet_approval_signature(
            &account_public_key,
            &constraints,
            &open.sid,
            &app_pk,
            &wallet_ct,
            &account_id,
            permissions.as_ref(),
            proof.as_ref(),
            &sdk::relay_auth_hash(&open.sid, RELAY_TOKEN),
            &sig_wallet,
        )
        .unwrap();

        let (app, wallet) =
            sdk::mlkem_decapsulate_keys(&bytes(&session["app_sk_hex"]), &wallet_ct, &open.sid)
                .unwrap();
        assert_eq!(app.as_slice(), bytes(&session["k_app_hex"]));
        assert_eq!(wallet.as_slice(), bytes(&session["k_wallet_hex"]));
        // This independent fixture must remain usable when the account layout changes.
        let reply: json::Value = json::from_str(include_str!(
            "../../../fixtures/connect/sign_result_ok_v1.json"
        ))
        .unwrap();
        let reply_wire = STANDARD
            .decode(reply["frame_base64"].as_str().unwrap())
            .unwrap();
        let frame = decode_connect_frame_bare(&reply_wire).unwrap();
        assert_eq!(frame.sid, open.sid);
        let ConnectPayloadV1::SignResultOk { signature } =
            sdk::open_envelope(&wallet, &frame).unwrap().payload
        else {
            panic!("expected a signed reply")
        };
        signature
            .signature
            .verify(&account_public_key, &bytes(&reply["message_hex"]))
            .unwrap();
    }
}
