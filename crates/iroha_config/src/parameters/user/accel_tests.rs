use super::*;

#[test]
fn accel_parse_respects_enable_simd_flag() {
    let user = Acceleration {
        enable_simd: false,
        enable_cuda: true,
        enable_metal: true,
        max_gpus: 0,
        merkle_min_leaves_gpu: 0,
        merkle_min_leaves_metal: 0,
        merkle_min_leaves_cuda: 0,
        prefer_cpu_sha2_max_leaves_aarch64: 0,
        prefer_cpu_sha2_max_leaves_x86: 0,
    };

    let actual = user.parse();
    assert!(!actual.enable_simd);
    assert!(actual.enable_cuda);
    assert_eq!(actual.max_gpus, None);
    assert_eq!(
        actual.merkle_min_leaves_gpu,
        defaults::accel::MERKLE_MIN_LEAVES_GPU
    );
}
