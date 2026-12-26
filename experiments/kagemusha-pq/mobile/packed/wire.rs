//! Canonical, fixed-shape Norito profile for one additional parent argument.
use super::*;
use norito::{DecodeLimits, NoritoDeserialize, NoritoSchema, NoritoSerialize};
#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::ResidueOpeningV1")]
struct Frame {
    version: u8,
    words: Vec<u8>,
}
pub(super) const WORDS: usize =
    12 + 2 * CLAIMS + QUERIES * (GROUPS + 3 * SALT + 4 * BITS * 4) + fri::WORDS;
pub(super) const LIMIT: usize = WORDS * 8 + 256;

impl Packed {
    pub(super) fn fields(&self) -> Vec<F> {
        let mut out = Vec::with_capacity(WORDS);
        for cap in self.caps {
            out.extend(cap.elements);
        }
        for value in &self.claims {
            out.extend(value.0);
        }
        for row in &self.queries {
            for opening in row {
                out.extend_from_slice(&opening.row);
                for s in &opening.siblings {
                    out.extend(s.elements);
                }
            }
        }
        out.extend(self.tail.words().into_iter().map(F::from_canonical_u64));
        assert_eq!(out.len(), WORDS);
        out
    }
    pub(super) fn encode(&self) -> Result<Vec<u8>> {
        let words = self
            .fields()
            .into_iter()
            .flat_map(|f| f.to_canonical_u64().to_le_bytes())
            .collect();
        let bytes = norito::encode_canonical(&Frame { version: 1, words })?;
        ensure!(bytes.len() <= LIMIT);
        Ok(bytes)
    }
    pub(super) fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!((8 * WORDS..=LIMIT).contains(&bytes.len()));
        let frame: Frame = norito::decode_canonical_with_limits(
            bytes,
            DecodeLimits::new(LIMIT, LIMIT, LIMIT, LIMIT * 4, 6),
        )?;
        ensure!(frame.version == 1 && frame.words.len() == 8 * WORDS);
        let values: Vec<_> = frame
            .words
            .as_chunks::<8>()
            .0
            .iter()
            .copied()
            .map(u64::from_le_bytes)
            .collect();
        ensure!(values.iter().all(|&x| x < F::ORDER));
        let mut it = values.iter().copied().map(F::from_canonical_u64);
        let mut read = || it.next().expect("checked word count");
        let caps = std::array::from_fn(|_| Digest {
            elements: std::array::from_fn(|_| read()),
        });
        let claims = (0..CLAIMS)
            .map(|_| QuadraticExtension([read(), read()]))
            .collect();
        let queries = (0..QUERIES)
            .map(|_| {
                WIDTHS
                    .iter()
                    .enumerate()
                    .map(|(j, &width)| Opening {
                        row: (0..width + if j == 0 { 0 } else { SALT })
                            .map(|_| read())
                            .collect(),
                        siblings: (0..BITS)
                            .map(|_| Digest {
                                elements: std::array::from_fn(|_| read()),
                            })
                            .collect(),
                    })
                    .collect()
            })
            .collect();
        ensure!(it.len() == fri::WORDS);
        let tail = fri::Tail::read(&values[WORDS - fri::WORDS..])?;
        let p = Self {
            caps,
            claims,
            queries,
            tail,
        };
        ensure!(p.encode()? == bytes, "noncanonical parent opening");
        Ok(p)
    }
}

#[test]
fn bounds_and_canonical_fields() {
    assert!(Packed::decode(&[]).is_err());
    assert!(Packed::decode(&vec![0; LIMIT + 1]).is_err());
    let bytes = norito::encode_canonical(&Frame {
        version: 1,
        words: vec![255; 8 * WORDS],
    })
    .unwrap();
    assert!(Packed::decode(&bytes).is_err());
}

#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::ResidueReceiveV1")]
struct Receive {
    version: u8,
    proof: Vec<u8>,
}

pub(super) const RECEIVE_LIMIT: usize = 192 * 1024;

pub(super) fn wrap(proof: &[u8]) -> Result<Vec<u8>> {
    let bytes = norito::encode_canonical(&Receive {
        version: 1,
        proof: proof.to_vec(),
    })?;
    ensure!(bytes.len() <= RECEIVE_LIMIT);
    Ok(bytes)
}

pub(super) fn unwrap(bytes: &[u8]) -> Result<Vec<u8>> {
    let n = RECEIVE_LIMIT;
    ensure!(!bytes.is_empty() && bytes.len() <= n);
    let v: Receive =
        norito::decode_canonical_with_limits(bytes, DecodeLimits::new(n, n, n, 4 * n, 6))?;
    ensure!(v.version == 1 && !v.proof.is_empty() && wrap(&v.proof)? == bytes);
    Ok(v.proof)
}
