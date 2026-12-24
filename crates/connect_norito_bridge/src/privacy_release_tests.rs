//! Secret bridge buffers are erased before their memory is released.

use super::*;

/// One allocation under observation and what it held when it was released.
struct Watched {
    allocation: *const u8,
    len: usize,
    at_release: Option<Vec<u8>>,
}

thread_local! {
    static WATCHED: RefCell<Option<Watched>> = const { RefCell::new(None) };
}

/// The test build's `free`: copy a watched allocation while it is still live, then release it.
///
/// # Safety
///
/// `allocation` must satisfy the contract of [`libc::free`].
pub(super) unsafe fn free(allocation: *mut libc::c_void) {
    WATCHED.with_borrow_mut(|watched| {
        if let Some(watched) = watched
            && watched.at_release.is_none()
            && watched.allocation == allocation.cast_const().cast::<u8>()
        {
            let live = unsafe { slice::from_raw_parts(watched.allocation, watched.len) };
            watched.at_release = Some(live.to_vec());
        }
    });
    unsafe { libc::free(allocation) }
}

/// Return the `len` bytes that `allocation` held at the moment `release` freed it.
fn contents_at_release(allocation: *const u8, len: usize, release: impl FnOnce()) -> Vec<u8> {
    WATCHED.set(Some(Watched {
        allocation,
        len,
        at_release: None,
    }));
    release();
    WATCHED
        .take()
        .and_then(|watched| watched.at_release)
        .expect("the watched allocation must be released")
}

fn privacy_buffer(bytes: &[u8]) -> *mut c_uchar {
    let mut payload = ptr::null_mut();
    let mut len = 0;
    unsafe { write_privacy_bytes(&mut payload, &mut len, bytes) }.expect("privacy buffer");
    assert_eq!(
        unsafe { slice::from_raw_parts(payload, len as usize) },
        bytes
    );
    payload
}

#[test]
fn privacy_buffer_is_erased_before_release() {
    let secret = [0xA5_u8; 97];
    let payload = privacy_buffer(&secret);
    let allocation = unsafe { privacy_buffer_header_from_payload(payload) }.cast::<u8>();
    let len = PRIVACY_BUFFER_HEADER_BYTES + secret.len();
    let released = contents_at_release(allocation, len, || iroha_privacy_free_buffer(payload));
    assert_eq!(released, vec![0; len]);
}

#[test]
fn clearing_a_live_privacy_buffer_erases_its_header_and_payload() {
    let secret = [0x5A_u8; 33];
    let payload = privacy_buffer(&secret);
    let allocation = unsafe { clear_privacy_allocated_buffer(payload) };
    let len = PRIVACY_BUFFER_HEADER_BYTES + secret.len();
    let live = unsafe { slice::from_raw_parts(allocation, len) }.to_vec();
    unsafe { free(allocation.cast()) };
    assert_eq!(live, vec![0; len]);
}

#[test]
fn confidential_memo_secret_is_erased_before_release() {
    for suite in [0, 1] {
        let mut public_key = ptr::null_mut();
        let mut public_key_len = 0;
        let mut secret_key = ptr::null_mut();
        let mut secret_key_len = 0;
        let status = unsafe {
            connect_norito_generate_confidential_memo_keypair_v1(
                suite,
                &mut public_key,
                &mut public_key_len,
                &mut secret_key,
                &mut secret_key_len,
            )
        };
        assert_eq!(status, 0);
        connect_norito_free(public_key);
        let len = secret_key_len as usize;
        assert!(
            unsafe { slice::from_raw_parts(secret_key, len) }
                .iter()
                .any(|byte| *byte != 0)
        );
        let released = contents_at_release(secret_key, len, || unsafe {
            connect_norito_confidential_memo_secret_free_v1(secret_key, secret_key_len);
        });
        // A failure must not print the secret.
        assert!(
            released.iter().all(|byte| *byte == 0),
            "suite {suite} released its secret without erasing it"
        );
    }
}
