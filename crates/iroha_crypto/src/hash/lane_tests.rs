//! Differential and known-answer checks for the independent-message kernels.

use super::{Hash, lanes::Kernel, lanes::WIDTH};
use crate::test_allocations::without_allocations;
use blake2::{
    Blake2b, Blake2bMac,
    digest::{
        Digest, Mac,
        consts::{U20, U32, U48, U64},
    },
};
use hex_literal::hex;

/// Check that the differential tests cannot quietly exercise only the scalar
/// fallback on an accelerated build. Each returned kernel is independently usable.
#[test]
fn detection_exposes_every_supported_kernel() {
    let expected = 1;
    #[cfg(all(
        target_arch = "aarch64",
        any(feature = "consensus", feature = "application")
    ))]
    let expected = if std::arch::is_aarch64_feature_detected!("neon") {
        expected + 1 + usize::from(std::arch::is_aarch64_feature_detected!("sha3"))
    } else {
        expected
    };
    #[cfg(all(
        target_arch = "x86_64",
        any(feature = "consensus", feature = "application")
    ))]
    let expected = expected + usize::from(std::is_x86_feature_detected!("avx2"));
    assert_eq!(Kernel::available().count(), expected);
    assert_eq!(Kernel::available().next(), Some(Kernel::SCALAR));
    assert_eq!(Kernel::available().next_back(), Some(Kernel::detected()));
    for (index, kernel) in Kernel::available().enumerate() {
        assert!(Kernel::available().take(index).all(|prior| prior != kernel));
    }
}

/// Qualification must execute the actual x86-64 kernel, never the scalar fallback.
#[test]
#[ignore = "requires an x86-64 AVX2 runner; run explicitly for hardware qualification"]
fn required_avx2_execution() {
    // `black_box` keeps this a runtime refusal on other hosts.
    assert!(
        std::hint::black_box(cfg!(target_arch = "x86_64")),
        "AVX2 qualification requires native x86-64 instructions"
    );
    assert_eq!(
        Kernel::available().count(),
        2,
        "AVX2 qualification requires an AVX2-capable CPU"
    );
    rfc_7693_appendix_e_and_short_messages();
    all_lengths_match_single_and_chunked_hashes();
    unequal_lengths_and_lane_isolation();
    long_messages_are_hashed_without_allocating();
}

/// RFC 7693 Appendix E's input generator, with unsigned 32-bit arithmetic.
fn sequence(len: usize) -> Vec<u8> {
    let mut a = 0xdead_4bad_u32.wrapping_mul(u32::try_from(len).unwrap());
    let mut b = 1_u32;
    (0..len)
        .map(|_| {
            (a, b) = (b, a.wrapping_add(b));
            b.to_be_bytes()[0]
        })
        .collect()
}

/// Build the RFC's unmarked transcript with the established implementation
/// for all four output sizes and keyed modes. The final digest itself is an
/// unkeyed 32-byte BLAKE2b, so every kernel can check the actual RFC answer.
#[test]
fn rfc_7693_appendix_e_and_short_messages() {
    let mut transcript = Vec::new();
    /// Append the unkeyed and keyed answers for one digest size in RFC order.
    macro_rules! append {
        ($size:ty, $bytes:literal) => {
            for len in [0, 3, 128, 129, 255, 1024] {
                let input = sequence(len);
                let digest = Blake2b::<$size>::digest(&input);
                transcript.extend_from_slice(&digest);
                if $bytes == 32 {
                    let mut raw = [0; Hash::LENGTH];
                    raw.copy_from_slice(&digest);
                    for kernel in Kernel::available() {
                        assert_eq!(
                            kernel.hash_four([input.as_slice(); WIDTH]),
                            [Hash::prehashed(raw); WIDTH]
                        );
                    }
                }
                let key = sequence($bytes);
                let mut keyed =
                    Blake2bMac::<$size>::new_with_salt_and_personal(Some(key.as_slice()), &[], &[])
                        .unwrap();
                Mac::update(&mut keyed, &input);
                transcript.extend_from_slice(&Mac::finalize(keyed).into_bytes());
            }
        };
    }
    append!(U20, 20);
    append!(U32, 32);
    append!(U48, 48);
    append!(U64, 64);
    let grand = hex!("c23a7800d98123bd10f506c61e29da5603d763b8bbad2e737f5e765a7bccd475");
    // Appendix A's "abc" digest uses a different size parameter. These
    // short known answers use the actual 32-byte parameter, before marking.
    let empty = hex!("0e5751c026e543b2e8ab2eb06099daa1d1e5df47778f7787faab45cdf12fe3a8");
    let abc = hex!("bddd813c634239723171ef3fee98579b94964e3bb1cb3e427262c8c068d52319");
    for (bytes, expected) in [
        (transcript.as_slice(), grand),
        (&b""[..], empty),
        (&b"abc"[..], abc),
    ] {
        let raw: [u8; Hash::LENGTH] = Blake2b::<U32>::digest(bytes).into();
        assert_eq!(raw, expected);
        for kernel in Kernel::available() {
            assert_eq!(
                kernel.hash_four([bytes; WIDTH]),
                [Hash::prehashed(expected); WIDTH]
            );
        }
    }
}

/// Exercise every final block width and unaligned starts with four different messages.
#[test]
fn all_lengths_match_single_and_chunked_hashes() {
    let data = sequence(WIDTH * 1025 + 1);
    for stride in 0..=1025 {
        let messages: [&[u8]; WIDTH] = std::array::from_fn(|i| &data[1 + i * stride..][..stride]);
        let expected = messages.map(|message| {
            let (left, right) = message.split_at(stride / 3);
            let hash = Hash::new(message);
            assert_eq!(hash, Hash::new_from_chunks(&[left, &[], right]));
            hash
        });
        for kernel in Kernel::available() {
            assert_eq!(kernel.hash_four(messages), expected, "{kernel:?} {stride}");
        }
    }
}

/// A mixed group must never share a byte count or a final flag.
#[test]
fn unequal_lengths_and_lane_isolation() {
    let data = sequence(513);
    for kernel in Kernel::available() {
        for mut lengths in [[0, 1, 127, 128], [129, 128, 128, 128], [511, 512, 513, 0]] {
            for _ in 0..WIDTH {
                let inputs = lengths.map(|n| &data[..n]);
                assert_eq!(kernel.hash_four(inputs), inputs.map(Hash::new));
                lengths.rotate_left(1);
            }
        }
        let mut input = [[0; 129]; WIDTH];
        for lane in 0..WIDTH {
            input[lane][128] = 1;
            let messages = input.each_ref().map(<[u8; 129]>::as_slice);
            assert_eq!(kernel.hash_four(messages), messages.map(Hash::new));
            input[lane][128] = 0;
        }
    }
}

/// Long messages use neither heap scratch nor a copy of the input.
#[test]
fn long_messages_are_hashed_without_allocating() {
    let stride = 262_169;
    let data = sequence(WIDTH * stride);
    let messages: [&[u8]; WIDTH] = std::array::from_fn(|i| &data[i * stride..][..stride]);
    for kernel in Kernel::available() {
        let digests = without_allocations(|| kernel.hash_four(messages));
        assert_eq!(digests, messages.map(Hash::new));
    }
}
