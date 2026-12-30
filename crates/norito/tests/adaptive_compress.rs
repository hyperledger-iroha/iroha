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

    for (size, level) in [(256, 1), (1024, 1), (4096, 1), (128 * 1024, 3)] {
        let mut value = vec![0u8; size];
        StdRng::seed_from_u64(517).fill(value.as_mut_slice());
        let plain = to_bytes(&value).unwrap();
        let explicit = to_compressed_bytes(&value, Some(CompressionConfig { level })).unwrap();
        assert!(plain.len() < explicit.len());
        let auto = to_bytes_auto(&value).unwrap();
        assert_eq!(auto, plain);
        assert_eq!(decode_from_bytes::<Vec<u8>>(&auto).unwrap(), value);
    }
}

#[cfg(feature = "compression")]
#[test]
fn adaptive_frame_accounts_for_alignment_when_zstd_expands_the_body() {
    use norito::{
        CompressionConfig, NoritoDeserialize, NoritoSchema, NoritoSerialize,
        core::{Header, WireLayout, WireLayoutGuard},
        decode_from_bytes, to_bytes, to_compressed_bytes,
    };
    use rand::{RngExt, SeedableRng, rngs::StdRng};

    #[derive(Debug, PartialEq, NoritoSerialize, NoritoDeserialize, NoritoSchema)]
    #[norito_schema(name = "norito.test.adaptive_compress.Aligned")]
    #[repr(align(64))]
    struct Aligned(Vec<u8>);

    let mut noise = vec![0u8; 1024];
    StdRng::seed_from_u64(517).fill(noise.as_mut_slice());
    let value = Aligned(noise);
    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        let _layout = WireLayoutGuard::enter(layout);
        let auto = to_bytes_auto(&value).unwrap();
        let header = Header::read(auto.as_slice()).unwrap();
        let plain = to_bytes(&value).unwrap();
        let encoded = to_compressed_bytes(&value, Some(CompressionConfig { level: 1 })).unwrap();
        assert!(encoded.len() - Header::SIZE > usize::try_from(header.length).unwrap());
        match layout {
            WireLayout::Fixed | WireLayout::Compact => {
                assert_eq!(header.compression, Compression::Zstd);
                assert!(auto.len() < plain.len());
            }
            WireLayout::Dense => {
                assert_eq!(header.compression, Compression::None);
                assert_eq!(auto, plain);
            }
        }
        assert_eq!(decode_from_bytes::<Aligned>(&auto).unwrap(), value);
    }
}
