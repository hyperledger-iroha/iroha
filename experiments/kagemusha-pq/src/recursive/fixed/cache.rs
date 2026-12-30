//! Optional, independently authenticated local public columns for verification.
//! The approved file hash covers every coefficient and retained node. The cap comes
//! only from the pinned circuit. Cyclic verification still authenticates each
//! opening. Neither the cache nor its digest belongs to a payment.

use anyhow::{Context, Result, ensure};
use norito::{DecodeLimits, NoritoDeserialize, NoritoSchema, NoritoSerialize};
use plonky2::{
    field::{
        polynomial::PolynomialCoeffs,
        types::{Field, Field64, PrimeField64},
    },
    hash::hash_types::HashOut,
    plonk::config::Hasher,
};
use sha2::{Digest, Sha384};

use super::{F, H, Oracle, Source, Verifier, cache_leaves, check_shape};

#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::PublicColumnsV1")]
struct PublicColumnsV1 {
    version: u8,
    circuit: [u8; 32],
    setup_sha384: [u8; 48],
    // Canonical LE u64 field words, polynomial-major in ascending degree.
    coefficients: Vec<u8>,
    // Four LE words per node. V1 uses the in-order pair layout over
    // cache_leaves(degree, size, cap.len()) for the pinned circuit.
    digests: Vec<u8>,
}

// Only trusted verifier data determine the lengths, log sizes and cap.
struct Layout<'a> {
    circuit: [u8; 32],
    setup: [u8; 48],
    width: usize,
    degree: usize,
    size: usize,
    cap: &'a [HashOut<F>],
}

fn word(bytes: &[u8; 8]) -> Result<F> {
    let n = u64::from_le_bytes(*bytes);
    ensure!(n < F::ORDER, "noncanonical public field");
    Ok(F::from_canonical_u64(n))
}

impl Layout<'_> {
    fn lengths(&self) -> Result<(usize, usize)> {
        ensure!(
            self.width != 0
                && self.degree.is_power_of_two()
                && self.size.is_power_of_two()
                && self.size.ilog2() as usize <= F::TWO_ADICITY
                && self.cap.len().is_power_of_two()
                && self.size >= self.degree
                && self.size > self.cap.len(),
            "invalid public column geometry"
        );
        let coefficients = self
            .width
            .checked_mul(self.degree)
            .and_then(|n| n.checked_mul(8))
            .context("public column length overflow")?;
        let leaves = cache_leaves(self.degree, self.size, self.cap.len());
        let digests = (leaves - self.cap.len())
            .checked_mul(64)
            .context("public digest length overflow")?;
        ensure!(
            coefficients.saturating_add(digests) < Verifier::MAX_PUBLIC_COLUMNS,
            "oversized public columns"
        );
        Ok((coefficients, digests))
    }

    fn encode(&self, oracle: &Oracle) -> Result<Vec<u8>> {
        let (poly_bytes, tree_bytes) = self.lengths()?;
        check_shape(oracle, self.width, self.degree, self.size, self.cap)?;
        let mut coefficients = Vec::with_capacity(poly_bytes);
        for p in &oracle.polynomials {
            for x in &p.coeffs {
                coefficients.extend_from_slice(&x.to_canonical_u64().to_le_bytes());
            }
        }
        let mut digests = Vec::with_capacity(tree_bytes);
        let nodes = &oracle.merkle_tree.digests;
        // An in-order subtree with S leaves stores S - 1 sibling pairs.
        // Removing two levels retains pair 4k + 3 for reduced pair k.
        // Restart at each cap boundary because S - 1 is odd.
        let stride = if nodes.len() == tree_bytes / 32 { 1 } else { 4 };
        for subtree in nodes.chunks_exact(nodes.len() / self.cap.len()) {
            for pair in subtree
                .as_chunks::<2>()
                .0
                .iter()
                .skip(stride - 1)
                .step_by(stride)
            {
                for &node in pair {
                    digests.extend_from_slice(&crate::digest_bytes(node));
                }
            }
        }
        ensure!(digests.len() == tree_bytes, "wrong public projection");
        let bytes = norito::encode_canonical(&PublicColumnsV1 {
            version: 1,
            circuit: self.circuit,
            setup_sha384: self.setup,
            coefficients,
            digests,
        })?;
        ensure!(
            bytes.len() <= Verifier::MAX_PUBLIC_COLUMNS,
            "oversized public columns"
        );
        Ok(bytes)
    }

    fn decode(&self, bytes: &[u8], expected: [u8; 48]) -> Result<Oracle> {
        let (poly_bytes, tree_bytes) = self.lengths()?;
        let n = bytes.len();
        ensure!(
            (poly_bytes + tree_bytes..=Verifier::MAX_PUBLIC_COLUMNS).contains(&n),
            "public column cache size"
        );
        ensure!(
            Sha384::digest(bytes).as_slice() == expected,
            "unapproved public columns"
        );
        // Norito verifies exact re-encoding. Both byte vectors are bounded.
        let limits = DecodeLimits::new(poly_bytes.max(tree_bytes), n, n, 2 * n + 4096, 8);
        let file: PublicColumnsV1 = norito::decode_canonical_with_limits(bytes, limits)?;
        ensure!(
            file.version == 1
                && file.circuit == self.circuit
                && file.setup_sha384 == self.setup
                && file.coefficients.len() == poly_bytes
                && file.digests.len() == tree_bytes,
            "wrong public column cache"
        );
        let mut oracle = Oracle::default();
        oracle.polynomials.reserve_exact(self.width);
        for column in file.coefficients.chunks_exact(self.degree * 8) {
            let mut coeffs = Vec::with_capacity(self.degree);
            for bytes in column.as_chunks::<8>().0 {
                coeffs.push(word(bytes)?);
            }
            oracle.polynomials.push(PolynomialCoeffs::new(coeffs));
        }
        drop(file.coefficients);
        oracle.degree_log = self.degree.ilog2() as usize;
        oracle.rate_bits = self.size.ilog2() as usize - oracle.degree_log;
        let tree = &mut oracle.merkle_tree;
        tree.cap.0.extend_from_slice(self.cap);
        tree.digests.reserve_exact(tree_bytes / 32);
        for node in file.digests.as_chunks::<32>().0 {
            let mut elements = [F::ZERO; 4];
            for (out, bytes) in elements.iter_mut().zip(node.as_chunks::<8>().0) {
                *out = word(bytes)?;
            }
            tree.digests.push(HashOut { elements });
        }
        // Each subtree stores its root's two children at the midpoint.
        let stride = tree.digests.len() / self.cap.len();
        for (nodes, &root) in tree.digests.chunks_exact(stride).zip(self.cap) {
            let mid = stride / 2;
            ensure!(
                H::two_to_one(nodes[mid - 1], nodes[mid]) == root,
                "wrong public subtree"
            );
        }
        check_shape(&oracle, self.width, self.degree, self.size, self.cap)?;
        Ok(oracle)
    }
}

impl Verifier {
    /// Upper bound for an independently installed public-column file, including its header.
    pub const MAX_PUBLIC_COLUMNS: usize = 64 * 1024 * 1024;

    fn cache_layout(&self, setup: [u8; 48]) -> Result<Layout<'_>> {
        ensure!(
            Sha384::digest(self.public_setup()?).as_slice() == setup,
            "wrong public column setup"
        );
        let common = &self.data.common;
        let key = &self.data.verifier_only;
        super::super::setup::check_role(key, 1, common)?;
        Ok(Layout {
            circuit: self.key_id(),
            setup,
            width: common.num_constants + common.config.num_routed_wires,
            degree: common.degree(),
            size: common.fri_params.lde_size(),
            cap: &key.constants_sigmas_cap.0,
        })
    }

    /// Export only the fixed, unsalted public oracle. Provision its SHA-384
    /// independently from this trusted build together with the exact setup pin.
    pub fn export_public_columns(&self, setup_sha384: [u8; 48]) -> Result<Vec<u8>> {
        self.cache_layout(setup_sha384)?
            .encode(self.public_oracle()?)
    }

    /// Install the approved verifier cache before any proof is processed.
    /// Never take the cache or expected hashes from a peer. On failure discard
    /// this installation rather than retrying with a peer-selected file.
    pub fn install_public_columns(
        &self,
        bytes: &[u8],
        expected_sha384: [u8; 48],
        setup_sha384: [u8; 48],
    ) -> Result<()> {
        ensure!(
            self.fixed.get().is_none(),
            "public columns already prepared"
        );
        let oracle = self
            .cache_layout(setup_sha384)?
            .decode(bytes, expected_sha384)?;
        self.fixed
            .set(Ok(Source::Public(Box::new(oracle))))
            .map_err(|_| anyhow::anyhow!("public columns already prepared"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plonky2::{hash::merkle_tree::MerkleTree, util::timing::TimingTree};

    #[test]
    fn reduced_cache_rebuilds_every_dense_opening_across_cap_boundaries() -> Result<()> {
        // A short column or a four-leaf span keeps the original tree.
        // Span eight is the first reduced layout. Also exercise the full
        // rate-five domain expansion with one, two and eight cap roots.
        for (degree, rate, cap_bits, grouped) in [
            (2, 3, 1, false),
            (4, 2, 2, false),
            (4, 1, 0, true),
            (4, 2, 1, true),
            (8, 5, 0, true),
            (8, 5, 1, true),
            (16, 2, 3, true),
            (16, 5, 3, true),
            (16, 6, 1, true),
        ] {
            let size = degree << rate;
            let width = 9;
            let polynomials = (0..width)
                .map(|k| {
                    PolynomialCoeffs::new(
                        (0..degree)
                            .map(|j| {
                                let v = F::from_canonical_usize(1 + j + degree * k);
                                if (j + k) % 3 == 0 { -v } else { v }
                            })
                            .collect(),
                    )
                })
                .collect();
            let dense = Oracle::from_coeffs(
                polynomials,
                rate,
                false,
                cap_bits,
                &mut TimingTree::default(),
                None,
            );
            let tree = &dense.merkle_tree;
            let layout = Layout {
                circuit: [17; 32],
                setup: [91; 48],
                width,
                degree,
                size,
                cap: &tree.cap.0,
            };
            let bytes = layout.encode(&dense)?;
            let mut restored = layout.decode(&bytes, Sha384::digest(&bytes).into())?;
            let leaves = if grouped { size / 4 } else { size };
            assert_eq!(
                restored.merkle_tree.digests.len(),
                2 * (leaves - tree.cap.len())
            );
            assert_eq!(layout.encode(&restored)?, bytes);
            for i in 0..size {
                let (row, path) = super::super::opening(&restored, i, size)?;
                assert_eq!(row, tree.get(i), "leaf {i} of {size}, cap {cap_bits}");
                assert_eq!(path, tree.prove(i), "leaf {i} of {size}, cap {cap_bits}");
            }
            if grouped {
                // Even with current circuit and setup pins, a full digest
                // vector must never be accepted as an alternative encoding.
                let mut file: PublicColumnsV1 = norito::decode_canonical(&bytes)?;
                file.digests = tree
                    .digests
                    .iter()
                    .flat_map(|&node| crate::digest_bytes(node))
                    .collect();
                let full = norito::encode_canonical(&file)?;
                assert!(layout.decode(&full, Sha384::digest(&full).into()).is_err());

                let mut file: PublicColumnsV1 = norito::decode_canonical(&bytes)?;
                let midpoint = file.digests.len() / tree.cap.len() / 2;
                file.digests[midpoint] ^= 1;
                let wrong = norito::encode_canonical(&file)?;
                assert!(
                    layout
                        .decode(&wrong, Sha384::digest(&wrong).into())
                        .is_err()
                );
                restored.merkle_tree.digests.pop();
                assert!(layout.encode(&restored).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn cache_binds_exact_fields_geometry_cap_and_setup() -> Result<()> {
        let mut oracle = Oracle::default();
        oracle
            .polynomials
            .push(PolynomialCoeffs::new(vec![F::ONE, F::NEG_ONE]));
        oracle.degree_log = 1;
        oracle.rate_bits = 2;
        let column = oracle.polynomials[0]
            .clone()
            .lde(2)
            .coset_fft(F::coset_shift())
            .values;
        let leaves = (0..8)
            .map(|i| vec![column[plonky2::util::reverse_bits(i, 3)]])
            .collect();
        oracle.merkle_tree = MerkleTree::new(leaves, 1);
        let mut layout = Layout {
            circuit: [7; 32],
            setup: [9; 48],
            width: 1,
            degree: 2,
            size: 8,
            cap: &oracle.merkle_tree.cap.0,
        };
        let bytes = layout.encode(&oracle)?;
        let pin = Sha384::digest(&bytes).into();
        let restored = layout.decode(&bytes, pin)?;
        assert_eq!(layout.encode(&restored)?, bytes);
        for i in 0..8 {
            let (row, path) = super::super::opening(&restored, i, 8)?;
            assert_eq!(row, oracle.merkle_tree.get(i));
            assert_eq!(path.siblings, oracle.merkle_tree.prove(i).siblings);
        }
        assert!(layout.decode(&bytes, [0; 48]).is_err());
        assert!(layout.decode(&bytes[..bytes.len() - 1], pin).is_err());
        let mut changed = bytes.clone();
        changed.push(0);
        assert!(
            layout
                .decode(&changed, Sha384::digest(&changed).into())
                .is_err()
        );
        for case in 0..8 {
            let mut file: PublicColumnsV1 = norito::decode_canonical(&bytes)?;
            match case {
                0 => file.version += 1,
                1 => file.setup_sha384[0] ^= 1,
                2 => file.circuit[0] ^= 1,
                3 => file.coefficients[..8].copy_from_slice(&F::ORDER.to_le_bytes()),
                4 => file.digests[..8].fill(255),
                5 => file.coefficients.push(0),
                6 => file.digests.truncate(32),
                _ => file.digests[64] ^= 1,
            }
            let bad = norito::encode_canonical(&file)?;
            assert!(layout.decode(&bad, Sha384::digest(&bad).into()).is_err());
        }
        layout.degree = 3;
        assert!(layout.decode(&bytes, pin).is_err());
        layout.degree = 2;
        layout.width = usize::MAX;
        assert!(layout.lengths().is_err());
        Ok(())
    }
}
