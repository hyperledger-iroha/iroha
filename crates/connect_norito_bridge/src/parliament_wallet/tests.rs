//! Public test vectors only. All new credential files live in private temporary directories.
use super::*;

const BOARD_BYTES: &[u8] =
    include_bytes!("../../../../fixtures/governance/anonymous_ballot_http_v1/board.nrt");
const BODY_BYTES: &[u8] =
    include_bytes!("../../../../fixtures/governance/anonymous_ballot_http_v1/body.nrt");

fn public() -> norito::json::Value {
    norito::json::from_str(include_str!(
        "../../../../fixtures/governance/anonymous_ballot_http_v1/wallet.json"
    ))
    .unwrap()
}
fn start_test(directory: &str) -> i64 {
    let p = public();
    let network = p["network"].as_str().unwrap();
    let account = p["account"].as_str().unwrap();
    let assignment = p["assignment"].as_str().unwrap();
    unsafe {
        connect_norito_parliament_wallet_register_v1(
            directory.as_ptr(),
            directory.len(),
            network.as_ptr(),
            network.len(),
            account.as_ptr(),
            account.len(),
            BODY_BYTES.as_ptr(),
            BODY_BYTES.len(),
            assignment.as_ptr(),
            assignment.len(),
        )
    }
}

#[test]
fn registration_is_consumed_once_and_binds_the_expected_draft() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("seat");
    let id = start_test(dir.to_str().unwrap());
    assert!(id > 0);
    let mut n = 0;
    let mut bytes = ptr::null_mut();
    let mut frame = ptr::null_mut();
    let mut m = 0;
    unsafe {
        assert_ne!(
            connect_norito_parliament_wallet_finish_v1(id, ptr::null_mut(), &mut n),
            0
        );
        assert_eq!(
            connect_norito_parliament_wallet_finish_v1(id, &mut bytes, &mut n),
            0
        );
        assert!(n > 0 && !bytes.is_null());
        assert_eq!(
            connect_norito_parliament_wallet_registration_frame_v1(bytes, n, &mut frame, &mut m),
            0
        );
        let from_json:iroha_data_model::governance::anonymous_ballot::RegisterParliamentCredentialV1=
            norito::json::from_slice(slice::from_raw_parts(bytes,n)).unwrap();
        assert_eq!(
            norito::encode_canonical(&from_json).unwrap(),
            slice::from_raw_parts(frame, m)
        );
        crate::connect_norito_free(frame);
        crate::connect_norito_free(bytes);
        assert_ne!(
            connect_norito_parliament_wallet_finish_v1(id, &mut bytes, &mut n),
            0
        );
        assert!(bytes.is_null() && n == 0);
    }
    assert_eq!(connect_norito_parliament_wallet_cancel_v1(id), 0);
    connect_norito_parliament_wallet_close_v1(id);
}

#[test]
fn cancellation_discards_and_closed_handles_never_resolve() {
    let root = tempfile::tempdir().unwrap();
    let first = start_test(root.path().join("first").to_str().unwrap());
    assert!(first > 0);
    assert_eq!(connect_norito_parliament_wallet_cancel_v1(first), 1);
    assert!(finish(first).is_none());
    let second = start_test(root.path().join("second").to_str().unwrap());
    assert!(second > first);
    assert!(!cancel(first));
    connect_norito_parliament_wallet_close_v1(second);
    connect_norito_parliament_wallet_close_v1(second);
    assert!(finish(second).is_none());
}

#[test]
fn disclosure_and_rejection_are_bounded_and_never_reveal_a_handle() {
    assert_eq!(connect_norito_parliament_wallet_revision_v1(), 1);
    let root = tempfile::tempdir().unwrap();
    let p = public();
    let network = p["network"].as_str().unwrap().as_bytes();
    let dir = root.path().to_str().unwrap().as_bytes();
    let board = BOARD_BYTES;
    let mut bytes = ptr::null_mut();
    let mut len = 0;
    unsafe {
        let inspect = |size, out, n| {
            connect_norito_parliament_wallet_disclosure_v1(
                network.as_ptr(),
                network.len(),
                board.as_ptr(),
                board.len(),
                board.as_ptr(),
                size,
                out,
                n,
            )
        };
        assert_eq!(inspect(board.len(), &mut bytes, &mut len), 0);
        assert!(len > 0 && len <= DISCLOSURE);
        crate::connect_norito_free(bytes);
        assert_ne!(inspect(BOARD + 1, &mut bytes, &mut len), 0);
        assert!(bytes.is_null() && len == 0);
        assert!(borrow(ptr::null(), 1, 8).is_none());
        let id = connect_norito_parliament_wallet_vote_v1(
            dir.as_ptr(),
            dir.len(),
            network.as_ptr(),
            network.len(),
            board.as_ptr(),
            board.len(),
            board.as_ptr(),
            board.len(),
            b"aye".as_ptr(),
            3,
            b"altered".as_ptr(),
            7,
        );
        if id != 0 {
            assert!(finish(id).is_none());
        }
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }
}
