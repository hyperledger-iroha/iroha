//! Automatic compression respects the compiled feature and keeps the shorter body.
#[test]
fn compress_auto_is_noop_without_compression_feature() {
    use norito::{Compression, core::heuristics::compress_auto};
    let payload = vec![0u8; 8 * 1024];
    let (algo, out) = compress_auto(payload.clone()).expect("compress_auto should not fail");
    // With `compression` disabled, we must not attempt to call into zstd and
    // should return the original payload unchanged. With `compression` enabled,
    // the selector should choose zstd for a sufficiently large payload.
    #[cfg(not(feature = "compression"))]
    {
        assert_eq!(algo, Compression::None);
        assert_eq!(out, payload);
    }
    #[cfg(feature = "compression")]
    {
        assert_eq!(algo, Compression::Zstd);
        assert!(out.len() < payload.len());
    }
}

#[test]
fn compress_auto_keeps_an_incompressible_payload() {
    let payload: Vec<u8> = (0..=255).collect();
    let original = payload.as_ptr();
    let (algorithm, body) = norito::core::heuristics::compress_auto(payload).unwrap();
    assert_eq!(algorithm, norito::Compression::None);
    assert_eq!(body.as_ptr(), original);
    assert!(body.iter().copied().eq(0..=255));
}
