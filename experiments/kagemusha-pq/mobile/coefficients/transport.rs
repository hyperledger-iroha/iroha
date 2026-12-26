//! Bounded experimental one-profile Norito wrapper. The authenticated
//! statement comes from the local wallet replay, never from this file.
use norito::{DecodeLimits, NoritoDeserialize, NoritoSchema, NoritoSerialize};
use std::{
    fs::File,
    io::{Read, Write},
};
pub const CAP: usize = 512 * 1024;
#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::OriginalCoefficientJointV1")]
pub struct Frame {
    pub version: u8,
    pub group: Vec<u8>,
    pub rounds: Vec<u8>,
    pub proof: Vec<u8>,
}
pub fn encode(frame: &Frame) -> Option<Vec<u8>> {
    if frame.version != 1
        || frame.group.len() != 1884
        || frame.rounds.len() != 800
        || !(6..=508 * 1024).contains(&frame.proof.len())
    {
        return None;
    }
    norito::encode_canonical(frame)
        .ok()
        .filter(|bytes| bytes.len() <= CAP)
}
pub fn decode(bytes: &[u8]) -> Option<Frame> {
    if !(2690..=CAP).contains(&bytes.len()) {
        return None;
    }
    let f: Frame =
        norito::decode_canonical_with_limits(bytes, DecodeLimits::new(CAP, CAP, CAP, CAP * 4, 6))
            .ok()?;
    (encode(&f)?.as_slice() == bytes).then_some(f)
}
pub fn load(path: &str, limit: usize) -> std::io::Result<Vec<u8>> {
    let mut v = Vec::new();
    File::open(path)?
        .take((limit + 1) as u64)
        .read_to_end(&mut v)?;
    if v.len() > limit {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    Ok(v)
}
pub fn persist(path: &str, bytes: &[u8]) -> std::io::Result<()> {
    File::create_new(path)?.write_all(bytes)
}
