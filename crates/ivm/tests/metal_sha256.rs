#[cfg(target_os = "macos")]
use crate::sha256_test_common::sha256_compress as sha256_compress_ref;

#[cfg(target_os = "macos")]
#[test]
fn test_metal_sha256_round() {
    if !ivm::metal_available() {
        eprintln!("No Metal GPU available; skipping test");
        return;
    }
    let block = [0u8; 64];
    let mut ref_state = [
        0x6a09e667u32,
        0xbb67ae85,
        0x3c6ef372,
        0xa54ff53a,
        0x510e527f,
        0x9b05688c,
        0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut metal_state = ref_state;
    ref_state = sha256_compress_ref(ref_state, &block);
    ivm::sha256_compress(&mut metal_state, &block);
    assert_eq!(metal_state, ref_state);
}
