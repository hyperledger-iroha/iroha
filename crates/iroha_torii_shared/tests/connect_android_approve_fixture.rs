//! Interop fixture checks for Android Connect approve frames.
use base64::Engine as _;
use iroha_data_model::account::AccountId;
use iroha_torii_shared::connect::{
    ConnectControlV1, FrameKind, decode_connect_frame_bare, encode_connect_frame_bare,
};
const ANDROID_ACCOUNT_ID: &str =
    "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8";
#[test]
fn decodes_android_approve_frame_fixture() {
    let hex = include_str!("fixtures/android_approve_frame.hex")
        .split_whitespace()
        .collect::<String>();
    let bytes = hex::decode(hex).expect("fixture hex should decode");
    let frame = decode_connect_frame_bare(&bytes).expect("Android fixture should decode");
    assert_eq!(
        encode_connect_frame_bare(&frame).expect("decoded frame should re-encode"),
        bytes,
        "Rust must preserve the Android wire bytes",
    );
    assert_eq!(frame.seq, 1);
    assert_eq!(frame.sid, [0xCDu8; 32]);
    assert!(matches!(
        frame.dir,
        iroha_torii_shared::connect::Dir::WalletToApp
    ));
    match frame.kind {
        FrameKind::Control(ConnectControlV1::Approve {
            wallet_ct,
            account_id,
            account_public_key,
            permissions,
            proof,
            sig_wallet,
        }) => {
            assert_eq!(wallet_ct, [0x07u8; 1088]);
            assert_eq!(account_id, ANDROID_ACCOUNT_ID);
            let parsed = AccountId::parse_encoded(&account_id)
                .expect("fixture account id should be encoded account literal");
            assert_eq!(parsed.to_string(), account_id);
            assert_eq!(
                AccountId::new(account_public_key).to_string(),
                account_id,
                "the frame's account key binds its account id"
            );
            assert!(
                !account_id.contains('@'),
                "fixture must not use historical account@domain literal"
            );
            assert_eq!(permissions, None);
            assert_eq!(proof, None);
            assert_eq!(sig_wallet.bytes(), [0x09u8; 64]);
        }
        _ => panic!("expected control approve frame"),
    }
}
#[test]
fn fixture_base64_roundtrip_sanity() {
    let hex = include_str!("fixtures/android_approve_frame.hex")
        .split_whitespace()
        .collect::<String>();
    let bytes = hex::decode(hex).expect("fixture hex should decode");
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .expect("base64 decode");
    assert_eq!(decoded, bytes);
}
