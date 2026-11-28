//! Adaptive frame selection and roundtrips through the public codec.
use norito::{Compression, to_bytes_auto};
fn header_compression_tag(bytes: &[u8]) -> u8 {
    // Offsets: 4 magic + 1 major + 1 minor + 16 schema = 22
    bytes[22]
}
#[test]
fn auto_small_payload_no_compress() {
    let val = vec![1u8, 2, 3, 4, 5];
    let bytes = to_bytes_auto(&val).expect("encode");
    assert_eq!(header_compression_tag(&bytes), Compression::None as u8);
}
#[cfg(feature = "compression")]
#[test]
fn auto_large_payload_uses_compress() {
    // A repetitive payload above the large-input threshold.
    let val = vec![0xABu8; 256 * 1024];
    let bytes = to_bytes_auto(&val).expect("encode");
    assert_eq!(header_compression_tag(&bytes), Compression::Zstd as u8);
}

#[cfg(feature = "compression")]
#[test]
fn incompressible_frame_uses_plain_payload_and_roundtrips() {
    use norito::{CompressionConfig, decode_from_bytes, to_bytes, to_compressed_bytes};
    use rand::{RngExt, SeedableRng, rngs::StdRng};

    let mut value = vec![0u8; 1024];
    StdRng::seed_from_u64(517).fill(value.as_mut_slice());
    let plain = to_bytes(&value).unwrap();
    let explicit = to_compressed_bytes(&value, Some(CompressionConfig { level: 1 })).unwrap();
    assert!(plain.len() < explicit.len());
    let auto = to_bytes_auto(&value).unwrap();
    assert_eq!(auto, plain);
    assert_eq!(decode_from_bytes::<Vec<u8>>(&auto).unwrap(), value);
}

#[cfg(feature = "compression")]
#[test]
fn adaptive_frame_accounts_for_alignment_when_zstd_expands_the_body() {
    use norito::{
        NoritoDeserialize, NoritoSchema, NoritoSerialize, core::Header, decode_from_bytes, to_bytes,
    };
    use rand::{RngExt, SeedableRng, rngs::StdRng};

    #[derive(Debug, PartialEq, NoritoSerialize, NoritoDeserialize, NoritoSchema)]
    #[norito_schema(name = "norito.test.adaptive_compress.Aligned")]
    #[repr(align(64))]
    struct Aligned(Vec<u8>);

    let mut noise = vec![0u8; 1024];
    StdRng::seed_from_u64(517).fill(noise.as_mut_slice());
    let value = Aligned(noise);
    let auto = to_bytes_auto(&value).unwrap();
    let header = Header::read(auto.as_slice()).unwrap();
    assert_eq!(header.compression, Compression::Zstd);
    assert!(auto.len() - Header::SIZE > usize::try_from(header.length).unwrap());
    assert!(auto.len() < to_bytes(&value).unwrap().len());
    assert_eq!(decode_from_bytes::<Aligned>(&auto).unwrap(), value);
}

#[cfg(feature = "compression")]
mod frame_size {
    use norito::core::{
        CompressionConfig, Header, NoritoDeserialize, NoritoSerialize, WireLayout, WireLayoutGuard,
        from_compressed_bytes, to_compressed_bytes,
    };

    use super::*;

    fn random_bytes(len: usize) -> Vec<u8> {
        let mut state = 0x6e6f_7269_746f_7831_u64;
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 24) as u8
            })
            .collect()
    }

    #[test]
    fn incompressible_frames_reuse_the_uncompressed_representation() {
        for size in [256, 4096, 128 * 1024] {
            let value = random_bytes(size);
            let level = if size < 32 * 1024 { 1 } else { 3 };
            let raw = to_compressed_bytes(&value, None).unwrap();
            let zstd = to_compressed_bytes(&value, Some(CompressionConfig { level })).unwrap();
            assert!(zstd.len() > raw.len());
            let auto = to_bytes_auto(&value).unwrap();
            assert_eq!(auto, raw);
            assert_eq!(
                from_compressed_bytes::<Vec<u8>>(&auto)
                    .unwrap()
                    .try_deserialize()
                    .unwrap(),
                value
            );
        }
    }

    #[derive(Debug, PartialEq, NoritoSerialize, NoritoDeserialize, norito::NoritoSchema)]
    #[norito_schema(name = "norito.test.adaptive_compress.AlignedBytes")]
    #[repr(align(64))]
    struct AlignedBytes(Vec<u8>);

    #[test]
    fn compression_compares_complete_frames_in_each_layout() {
        let value = AlignedBytes(random_bytes(4096));
        for layout in [WireLayout::Compact, WireLayout::Dense] {
            let _layout = WireLayoutGuard::enter(layout);
            let raw = to_compressed_bytes(&value, None).unwrap();
            let zstd = to_compressed_bytes(&value, Some(CompressionConfig { level: 1 })).unwrap();
            let payload_len = Header::read(raw.as_slice()).unwrap().length as usize;
            assert!(zstd.len() > Header::SIZE + payload_len);
            let auto = to_bytes_auto(&value).unwrap();
            if layout == WireLayout::Dense {
                assert_eq!(raw.len(), Header::SIZE + payload_len);
                assert_eq!(auto, raw);
            } else {
                assert_eq!(raw.len(), Header::SIZE + 24 + payload_len);
                assert!(zstd.len() < raw.len());
                assert_eq!(header_compression_tag(&auto), Compression::Zstd as u8);
                assert!(auto.len() < raw.len());
            }
            assert_eq!(
                from_compressed_bytes::<AlignedBytes>(&auto)
                    .unwrap()
                    .try_deserialize()
                    .unwrap(),
                value
            );
        }
    }
}
