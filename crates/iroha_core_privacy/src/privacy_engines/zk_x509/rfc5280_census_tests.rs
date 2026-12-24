//! Structural degree and public event counts for the RFC first-move argument.
//!
//! This bounds operations in the generic local AIR. It does not infer a
//! credential from arbitrary satisfying rows or establish the external joins.

use super::*;

const AUX_WORDS: usize = ZK_X509_RFC5280_STARK_AUX_WIDTH_V1.div_ceil(64);

/// A syntactic upper bound, even when actual coefficients vanish or cancel.
/// Independently count total degree, base, auxiliary and fixed inputs.
/// The two auxiliary rows share indices only for the occurrence bitmap.
#[derive(Clone, Copy, Debug)]
struct Bounds {
    degree: [u16; 4],
    auxiliary: [u64; AUX_WORDS],
    canonical: bool,
}

impl Bounds {
    fn input(group: usize) -> Self {
        let mut result = Self::ZERO;
        result.degree[0] = 1;
        result.degree[group] = 1;
        result
    }

    fn auxiliary_input(column: usize) -> Self {
        let mut result = Self::input(2);
        result.auxiliary[column / 64] = 1 << (column % 64);
        result
    }
}

impl PolynomialAirFieldV1 for Bounds {
    const ZERO: Self = Self {
        degree: [0; 4],
        auxiliary: [0; AUX_WORDS],
        canonical: true,
    };
    const ONE: Self = Self::ZERO;

    fn from_base(value: F) -> Self {
        Self {
            canonical: value.is_canonical(),
            ..Self::ZERO
        }
    }

    fn is_canonical(self) -> bool {
        self.canonical
    }

    fn add(self, other: Self) -> Self {
        Self {
            degree: core::array::from_fn(|i| self.degree[i].max(other.degree[i])),
            auxiliary: core::array::from_fn(|i| self.auxiliary[i] | other.auxiliary[i]),
            canonical: self.canonical && other.canonical,
        }
    }

    fn sub(self, other: Self) -> Self {
        self.add(other)
    }

    fn mul(self, other: Self) -> Self {
        Self {
            degree: core::array::from_fn(|i| self.degree[i].checked_add(other.degree[i]).unwrap()),
            ..self.add(other)
        }
    }

    fn mul_base(self, coefficient: F) -> Self {
        self.mul(Self::from_base(coefficient))
    }
}

#[test]
fn bounds_retain_cancellation_and_detect_an_extra_fixed_factor() {
    let base = Bounds::input(1);
    let auxiliary = Bounds::auxiliary_input(64);
    let fixed = Bounds::input(3);
    let term = base.mul(auxiliary).mul(base).mul(fixed);
    assert_eq!(term.sub(term).degree, [4, 2, 1, 1]);
    assert_eq!(term.mul_base(F::ZERO).degree, term.degree);
    assert_eq!(term.mul(fixed).degree, [5, 2, 1, 2]);
    assert_eq!(term.auxiliary[1], 1);
    assert_eq!(term.add(Bounds::auxiliary_input(63)).auxiliary[0], 1 << 63);
    assert!(!term.mul_base(F(GOLDILOCKS_MODULUS_V1)).is_canonical());
}

#[test]
fn local_rfc_air_bounds_every_residue_including_fixed_selectors() {
    // The challenges are validated, then treated as constants in the column variables.
    let tuple = |start| {
        core::array::from_fn(|lane| {
            core::array::from_fn(|index| F(start + (12 * lane + index) as u64))
        })
    };
    let der = ZkX509DerStarkChallengesV1 {
        tuple: tuple(100),
        byte_lookup: [F(200), F(201), F(202), F(203)],
    };
    let rfc = ZkX509Rfc5280StarkChallengesV1 { tuple: tuple(300) };
    let base = [Bounds::input(1); ZK_X509_RFC5280_STARK_BASE_WIDTH_V1];
    let aux = core::array::from_fn(Bounds::auxiliary_input);
    let fixed = [Bounds::input(3); ZK_X509_RFC5280_STARK_FIXED_WIDTH_V1];
    let residues =
        evaluate_zk_x509_rfc5280_local_residues_v1(&base, &base, &aux, &aux, &fixed, &der, &rfc)
            .expect("local verifier equations");
    assert_eq!(residues.len(), 2_179);
    let mut histogram = [0_usize; 5];
    for (index, value) in residues.iter().enumerate() {
        assert!(value.is_canonical(), "residue {index}");
        let degree = value.degree[0];
        assert!(
            degree <= u16::from(ZK_X509_RFC5280_STARK_CONSTRAINT_DEGREE_V1),
            "residue {index} has syntactic degree {degree}"
        );
        histogram[usize::from(degree)] += 1;
    }
    assert_eq!(histogram, [0, 1, 917, 600, 661]);
    let upper = residues.into_iter().fold(Bounds::ZERO, Bounds::add);
    assert_eq!(upper.degree, [4, 3, 2, 3]);
    for column in 0..ZK_X509_RFC5280_STARK_AUX_WIDTH_V1 {
        assert_ne!(
            upper.auxiliary[column / 64] & (1 << (column % 64)),
            0,
            "column {column}"
        );
    }
}

/// The degree in one lane's tuple challenges. Products use the larger
/// side. For reciprocal sums, clear at most all source and query factors,
/// omitting one factor from each summand. Weights do not increase degree.
fn comparison_degrees(outputs: [usize; 9], rows: [usize; FAMILY_COUNT_V1]) -> [usize; 19] {
    use ZkX509Rfc5280StarkFamilyV1 as Family;

    let count = |family: Family| rows[family as usize];
    let bytes = count(Family::SourceByte);
    let nodes = count(Family::SourceNode);
    let rules = ZK_X509_RFC5280_GRAMMAR_RULE_COUNT_V1;
    let ordinals = count(Family::Grammar) - rules;
    let non_roots = nodes - MAX_SOURCE_DOCUMENTS_V1;
    let fixed = count(Family::FixedByte);
    let names = count(Family::NameValue);
    let decimal = count(Family::Decimal);
    let serial = count(Family::SerialSource);
    let endpoints = copy_census::EQUALITY_ROWS + copy_census::EMBEDDED_ROWS;
    let sources = serial + decimal + numeric::RELATION_SLOTS_V1 + fixed + endpoints;
    let consumers = count(Family::SerialCompare)
        + numeric::TEMPORAL_SLOTS_V1 * (CALENDAR_COPY_PHASES_V1 - 1)
        + numeric::RELATION_SLOTS_V1
        + names
        + endpoints;
    assert_eq!((sources, consumers), (30_311, 21_471));
    let shared = serial
        + count(Family::OutputProducer)
        + count(Family::BasicConstraints)
        + count(Family::SignatureScalar)
        + 2 * endpoints;
    let byte_lookup = bytes + shared + fixed + names + decimal - 1;
    let node_lookup = nodes + shared - 1;
    let profile = count(Family::SemanticSource) + nodes + 2 * (fixed + names) - 1;
    let numeric = nodes + 2 * numeric::TEMPORAL_SLOTS_V1 + count(Family::Relation) - 1;
    let mut degrees = [0; 19];
    degrees[..9].copy_from_slice(&outputs);
    degrees[9..].copy_from_slice(&[
        sources.max(consumers),
        ordinals.max(non_roots),
        byte_lookup,
        node_lookup,
        rules + nodes - 1,
        nodes + non_roots - 1,
        profile,
        numeric,
        outputs[1] + outputs[2] + outputs[3] + outputs[6],
        outputs[7],
    ]);
    degrees
}

#[test]
fn first_move_census_matches_fixed_output_selectors_and_degree_budget() {
    use ZkX509Rfc5280StarkFamilyV1 as Family;
    let mut largest = [0; 19];
    for subset in 0_u8..16 {
        let disclosures = subset.count_ones() as usize;
        let mut shape = ZkX509Rfc5280StarkShapeV1 {
            disclosed_attribute_count: u8::try_from(disclosures).unwrap(),
            ..ZkX509Rfc5280StarkShapeV1::default()
        };
        for (slot, index) in shape
            .disclosed_attribute_indices
            .iter_mut()
            .zip((0_u8..4).filter(|&i| subset & (1 << i) != 0))
        {
            *slot = index;
        }
        let schedule = compile_zk_x509_rfc5280_stark_fixed_schedule_v1(shape).unwrap();
        // Independent role codes and lengths in channel order. Equal counts
        // alone would miss a changed offset, duplicate channel or swapped role.
        let mut channels = vec![(1, 91), (1, 91), (1, 91), (1, 8), (1, 20)];
        channels.extend([(1, 8), (1, 256)].repeat(disclosures));
        channels.extend([(2, 4096), (2, 8)].repeat(3));
        channels.push((9, 1));
        channels.extend([(5, 72), (5, 8), (6, 65)].repeat(3));
        channels.extend([
            (3, 4096),
            (3, 8),
            (4, 4096),
            (4, 8),
            (5, 72),
            (5, 8),
            (6, 65),
            (6, 65),
            (7, 91),
            (8, 91),
        ]);
        let expected = channels
            .iter()
            .enumerate()
            .flat_map(|(channel, &(role, len))| {
                (0..len).map(move |offset| (F(role), F(channel as u64), F(offset)))
            })
            .collect::<Vec<_>>();
        assert_eq!(schedule.output_topology.len(), expected.len());
        let mut counts = [[0; OUTPUT_ROLE_COUNT_V1]; 2];
        for (side, family) in [Family::OutputProducer, Family::OutputConsumer]
            .into_iter()
            .enumerate()
        {
            let start = schedule.starts[family as usize];
            for ordinal in 0..schedule.counts[family as usize] {
                let fixed = schedule.fixed_row(start + ordinal).unwrap();
                if let Some(&(role, channel, offset)) = expected.get(ordinal) {
                    assert_eq!(fixed[FIX_EXPECTED], role);
                    assert_eq!(fixed[FIX_EXPECTED + 1], channel);
                    assert_eq!(fixed[FIX_EXPECTED + 4], offset);
                } else {
                    assert_eq!(fixed[FIX_REQUIRED_ACTIVE], F::ZERO);
                }
                let mut selected = 0;
                for endpoint in [false, true] {
                    for (role, count) in counts[side].iter_mut().enumerate() {
                        let selector = fixed[output_role_fixed_selector_column_v1(role, endpoint)];
                        if selector != F::ZERO {
                            assert_eq!(selector, F::ONE);
                            assert_eq!(usize::from(endpoint), side);
                            assert_eq!(fixed[FIX_REQUIRED_ACTIVE], F::ONE);
                            assert_eq!(fixed[FIX_EXPECTED], F(role as u64 + 1));
                            assert_eq!(
                                fixed[FIX_EXPECTED + 2],
                                F(if endpoint {
                                    OUTPUT_CONSUMER_ENDPOINTS_V1[role]
                                } else {
                                    1
                                })
                            );
                            assert_eq!(fixed[FIX_EXPECTED + 3], F::ZERO);
                            assert_eq!(fixed[FIX_EXPECTED + 5], F(u64::from(!endpoint)));
                            *count += 1;
                            selected += 1;
                        }
                    }
                }
                assert_eq!(
                    selected,
                    usize::from(ordinal < schedule.output_topology.len())
                );
            }
        }
        assert_eq!(counts[0], counts[1]);
        assert_eq!(
            counts[0],
            [
                301 + 264 * disclosures,
                12_312,
                4104,
                4104,
                320,
                325,
                91,
                91,
                1
            ]
        );
        let degrees = comparison_degrees(counts[0], schedule.counts);
        for (maximum, degree) in largest.iter_mut().zip(degrees) {
            *maximum = degree.max(*maximum);
        }
    }
    assert_eq!(
        largest[9..],
        [
            30_311, 38_912, 101_894, 82_382, 38_997, 77_804, 120_831, 39_201, 20_611, 91
        ]
    );
    assert!(largest.len() <= ZK_X509_RFC5280_STARK_COMPRESSED_RELATIONS_V1);
    assert!(
        largest
            .iter()
            .all(|&d| d <= ZK_X509_RFC5280_STARK_RELATION_EVENT_BOUND_V1)
    );
    let numerator: u128 = largest.into_iter().map(|d| (d as u128).pow(4)).sum();
    assert_eq!(numerator, 411_677_749_241_147_375_707);
    // 64 candidate pairs and four lanes, using p-1 > 255 * 2^56.
    // Cancel the common 2^181 before comparing, to fit u128.
    assert!(u128::from(GOLDILOCKS_MODULUS_V1 - 1) > 255_u128 << 56);
    assert!(64 * numerator < 255_u128.pow(4) << (4 * 56 - 181));
}
