//! Compression-related Norito roundtrips and corruption coverage.
#![allow(clippy::manual_div_ceil)]
use iroha_schema::IntoSchema;
use norito::core::*;
#[derive(IntoSchema, NoritoSerialize, NoritoDeserialize)]
#[repr(C)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "norito.test.compression.Data")]
struct Data {
    a: u32,
    b: u32,
    c: u32,
    d: u32,
    e: u32,
    f: u32,
    g: u32,
    h: u32,
}
impl Data {
    fn new(val: u32) -> Self {
        Self {
            a: val,
            b: val,
            c: val,
            d: val,
            e: val,
            f: val,
            g: val,
            h: val,
        }
    }
}
#[cfg(feature = "compression")]
#[test]
fn zstd_roundtrip() {
    let d = Data::new(1);
    let cfg = CompressionConfig { level: 1 };
    let bytes = to_compressed_bytes(&d, Some(cfg)).unwrap();
    assert!(bytes.len() < to_bytes(&d).unwrap().len());
    let archived = from_compressed_bytes::<Data>(&bytes).unwrap();
    let decoded = archived.deserialize();
    assert_eq!(decoded.a, 1);
}
#[cfg(feature = "compression")]
#[test]
fn deterministic_compression() {
    let d = Data::new(2);
    let cfg = CompressionConfig { level: 1 };
    let b1 = to_compressed_bytes(&d, Some(cfg)).unwrap();
    let b2 = to_compressed_bytes(&d, Some(cfg)).unwrap();
    assert_eq!(b1, b2);
}

// Use an independently compressed body to test both feature configurations.
fn zstd_byte_frame(value: u8) -> Vec<u8> {
    let mut frame = to_bytes(&value).unwrap();
    frame.truncate(Header::SIZE);
    frame[22] = Compression::Zstd as u8;
    frame.extend(zstd::encode_all(&[value][..], 1).unwrap());
    frame
}

#[cfg(not(feature = "compression"))]
#[test]
fn compressed_archive_rejects_zstd_when_disabled() {
    let value = 42_u8;
    let frame = zstd_byte_frame(value);
    for result in [
        to_compressed_bytes(&value, Some(CompressionConfig::default())).map(|_| ()),
        from_compressed_bytes::<u8>(&frame).map(|_| ()),
        norito::decode_from_bytes::<u8>(&frame).map(|_| ()),
        norito::decode_from_reader::<_, u8>(frame.as_slice()).map(|_| ()),
    ] {
        let Err(Error::Io(error)) = result else {
            panic!("expected disabled compression error, got {result:?}");
        };
        assert_eq!(error.kind(), std::io::ErrorKind::Other);
        assert_eq!(error.to_string(), "compression support disabled");
    }
}

#[cfg(feature = "compression")]
#[test]
fn explicit_compression_preserves_plain_header_and_keeps_larger_body() {
    let value = 42_u8;
    let plain = to_bytes(&value).unwrap();
    assert_eq!(to_compressed_bytes(&value, None).unwrap(), plain);
    let bytes = to_compressed_bytes(&value, Some(CompressionConfig { level: 1 })).unwrap();
    assert_eq!(bytes, zstd_byte_frame(value));
    assert!(bytes.len() > plain.len());
    assert_eq!(
        from_compressed_bytes::<u8>(&bytes).unwrap().deserialize(),
        value
    );
}

#[cfg(feature = "compression")]
#[test]
fn compressed_archive_requires_one_frame_with_exact_length_and_checksum() {
    let bytes = to_compressed_bytes(&42_u8, Some(CompressionConfig { level: 1 })).unwrap();
    let mut invalid = bytes.clone();
    invalid.extend(zstd::encode_all(std::io::empty(), 1).unwrap());
    assert!(matches!(
        from_compressed_bytes::<u8>(&invalid),
        Err(Error::LengthMismatch)
    ));

    // The encoded length occupies bytes 23..31, followed by the CRC64.
    for len in [0_u64, 2] {
        let mut invalid = bytes.clone();
        invalid[23..31].copy_from_slice(&len.to_le_bytes());
        assert!(matches!(
            from_compressed_bytes::<u8>(&invalid),
            Err(Error::LengthMismatch)
        ));
    }
    let mut invalid = bytes;
    invalid[31] ^= 1;
    assert!(matches!(
        from_compressed_bytes::<u8>(&invalid),
        Err(Error::ChecksumMismatch)
    ));
}
#[test]
fn no_compression() {
    let d = Data::new(3);
    let bytes = to_compressed_bytes(&d, None).unwrap();
    assert_eq!(bytes, to_bytes(&d).unwrap());
    let archived = from_compressed_bytes::<Data>(&bytes).unwrap();
    let decoded = archived.deserialize();
    assert_eq!(decoded.d, 3);
}
#[cfg(feature = "compression")]
#[test]
fn compressed_vec_roundtrip() {
    let payload: Vec<u32> = (0..128).collect();
    let bytes = to_compressed_bytes(&payload, Some(CompressionConfig { level: 1 })).unwrap();
    let archived = from_compressed_bytes::<Vec<u32>>(&bytes).unwrap();
    let decoded = archived.deserialize();
    assert_eq!(decoded, payload);
}
#[cfg(feature = "compression")]
#[test]
fn corrupt_data() {
    let d = Data::new(4);
    let cfg = CompressionConfig { level: 0 };
    let mut bytes = to_compressed_bytes(&d, Some(cfg)).unwrap();
    bytes[Header::SIZE + 1] ^= 0xFF; // corrupt the payload
    assert!(from_compressed_bytes::<Data>(&bytes).is_err());
}
#[cfg(feature = "gpu-compression")]
#[test]
fn gpu_zstd_roundtrip() {
    if !gpu_zstd::available() {
        return;
    }
    // The string length prefix takes the payload just past the cutoff.
    let text = "abcd".repeat(heuristics::get().min_compress_bytes_gpu / 4);
    let bytes = to_compressed_bytes(&text, Some(CompressionConfig { level: 1 })).unwrap();
    assert!(
        gpu_zstd::available(),
        "sampled compression failed validation"
    );
    let archived = from_compressed_bytes::<String>(&bytes).unwrap();
    assert_eq!(archived.try_deserialize().unwrap(), text);
}
