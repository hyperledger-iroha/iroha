//! Bounded transport for a single public opening equation. The caller
//! has to establish the statement independently. Never a wallet verdict.
use anyhow::{Result, ensure};
use norito::{
    DecodeLimits, NoritoDeserialize, NoritoSchema, NoritoSerialize,
    core::{WireLayout, WireLayoutGuard, to_bytes_bounded},
};
use zeroize::Zeroizing;
#[path = "reader.rs"]
mod reader;

pub(super) const IMAGE: usize = 1024 * 128 * 8;
pub(super) const RESPONSE: usize = 16 * 9344 * 6;
pub(super) const BODY: usize = IMAGE + 16 + RESPONSE;
const HEADER: usize = 48 + 48 + 21 * 16;
const MAX: usize = HEADER + BODY + 96;

#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::ByteEquationV1")]
struct Packet {
    version: u8,
    statement: Vec<u8>,
    body: Vec<u8>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Statement {
    pub(super) context: [u8; 48],
    pub(super) digest: [u8; 48],
    pub(super) point: [[u64; 2]; 20],
    pub(super) value: [u64; 2],
}
impl Statement {
    fn raw(&self) -> Vec<u8> {
        let mut h = Vec::with_capacity(HEADER);
        h.extend(self.context);
        h.extend(self.digest);
        for x in self.point.iter().chain([&self.value]) {
            for a in x {
                h.extend(a.to_le_bytes());
            }
        }
        h
    }
    fn parse(buf: &[u8]) -> Result<Self> {
        ensure!(buf.len() == HEADER, "statement length");
        let words = buf[96..].as_chunks::<8>().0;
        let limb = |i: usize| u64::from_le_bytes(words[i]);
        let read = |i: usize| [limb(i * 2), limb(i * 2 + 1)];
        Ok(Self {
            context: buf[..48].try_into()?,
            digest: buf[48..96].try_into()?,
            point: std::array::from_fn(read),
            value: read(20),
        })
    }
    pub(super) fn frame(&self, body: Vec<u8>) -> Result<Zeroizing<Vec<u8>>> {
        ensure!(body.len() == BODY, "opening length");
        let _guard = WireLayoutGuard::enter(WireLayout::Compact);
        Ok(Zeroizing::new(to_bytes_bounded(
            &Packet {
                version: 1,
                statement: self.raw(),
                body,
            },
            MAX,
        )?))
    }
}
pub(super) fn check(buf: &[u8], expected: Option<&Statement>) -> Result<()> {
    ensure!((HEADER + BODY..=MAX).contains(&buf.len()), "packet width");
    let packet: Packet =
        norito::decode_canonical_with_limits(buf, DecodeLimits::new(BODY, MAX, MAX, MAX * 4, 8))?;
    ensure!(
        packet.version == 1 && packet.body.len() == BODY,
        "opening layout"
    );
    let s = Statement::parse(&packet.statement)?;
    ensure!(expected.is_none_or(|p| p == &s), "changed statement");
    reader::check(&s.context, &s.digest, s.point, s.value, &packet.body).map_err(anyhow::Error::msg)
}

/// Verify an equation on stdin without keys or the private table. This
/// command can check an arbitrary statement, including one from an
/// untrusted source. The result has no policy or payment interpretation.
pub fn read_equation() -> Result<()> {
    use std::io::Read;
    let mut buf = Zeroizing::new(Vec::new());
    std::io::stdin()
        .lock()
        .take((MAX + 1) as u64)
        .read_to_end(&mut buf)?;
    check(&buf, None)?;
    println!("equation=checked");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn statement_width_and_canonical_limbs() -> Result<()> {
        let s = Statement {
            context: [0; 48],
            digest: [1; 48],
            point: [[2, 3]; 20],
            value: [4, 5],
        };
        let raw = s.raw();
        assert_eq!(raw.len(), HEADER);
        ensure!(Statement::parse(&raw)? == s);
        assert!(Statement::parse(&raw[1..]).is_err());
        assert!(s.frame(vec![]).is_err());
        assert!(check(&[], None).is_err());
        assert!(check(&vec![0; MAX + 1], None).is_err());
        Ok(())
    }
}
