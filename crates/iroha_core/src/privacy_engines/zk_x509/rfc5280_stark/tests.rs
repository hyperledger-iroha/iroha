use sha2::{Digest as _, Sha256};

use super::*;
use crate::privacy_engines::zk_x509::{
    der_air::build_zk_x509_rfc5280_trace_v1, relation::tests::fixture,
};

fn challenges_v1() -> ZkX509Rfc5280StarkChallengesV1 {
    ZkX509Rfc5280StarkChallengesV1 {
        tuple: core::array::from_fn(|lane| {
            core::array::from_fn(|slot| {
                F(u64::try_from(10_000 + lane * 100 + slot).expect("challenge fits"))
            })
        }),
    }
}

fn der_challenges_v1() -> ZkX509DerStarkChallengesV1 {
    ZkX509DerStarkChallengesV1 {
        tuple: core::array::from_fn(|lane| {
            core::array::from_fn(|slot| {
                F(u64::try_from(20_000 + lane * 100 + slot).expect("challenge fits"))
            })
        }),
        byte_lookup: core::array::from_fn(|lane| {
            F(u64::try_from(30_000 + lane).expect("challenge fits"))
        }),
    }
}

fn terminal_claims_v1() -> ZkX509Rfc5280StarkTerminalClaimsV1 {
    ZkX509Rfc5280StarkTerminalClaimsV1::canonical_identity_v1()
}

fn recompute_output_aggregates_v1(claims: &mut ZkX509Rfc5280StarkTerminalClaimsV1) {
    for lane in 0..ZK_X509_RFC5280_STARK_BUS_LANES_V1 {
        claims.relations[4][lane] = claims.output_roles.iter().fold(F::ONE, |product, role| {
            product.mul(role.producer_products[lane])
        });
        claims.relations[5][lane] = claims.output_roles.iter().fold(F::ONE, |product, role| {
            product.mul(role.consumer_products[lane])
        });
    }
}

fn nontrivial_terminal_claims_v1() -> ZkX509Rfc5280StarkTerminalClaimsV1 {
    let mut claims = terminal_claims_v1();
    claims.relations[0] =
        core::array::from_fn(|lane| F(100 + u64::try_from(lane).expect("small DER byte lane")));
    claims.relations[1] =
        core::array::from_fn(|lane| F(200 + u64::try_from(lane).expect("small DER node lane")));
    for (role_index, role) in claims.output_roles.iter_mut().enumerate() {
        for lane in 0..ZK_X509_RFC5280_STARK_BUS_LANES_V1 {
            role.producer_products[lane] =
                F(1_000 + u64::try_from(role_index * 100 + lane).expect("small producer fixture"));
            role.consumer_products[lane] =
                F(2_000 + u64::try_from(role_index * 100 + lane).expect("small consumer fixture"));
        }
    }
    recompute_output_aggregates_v1(&mut claims);
    claims
}

fn terminal_aux_v1(claims: ZkX509Rfc5280StarkTerminalClaimsV1) -> ZkX509Rfc5280StarkAuxRowV1 {
    let mut aux = [F::ZERO; ZK_X509_RFC5280_STARK_AUX_WIDTH_V1];
    for (_, relation, after) in RFC5280_TERMINAL_CLAIM_RELATIONS_V1 {
        aux[after..after + ZK_X509_RFC5280_STARK_BUS_LANES_V1]
            .copy_from_slice(&claims.relations[relation]);
    }
    for role_index in 0..OUTPUT_ROLE_COUNT_V1 {
        for consumer in [false, true] {
            let products = if consumer {
                claims.output_roles[role_index].consumer_products
            } else {
                claims.output_roles[role_index].producer_products
            };
            for (lane, product) in products.into_iter().enumerate() {
                aux[output_role_aux_column_v1(role_index, consumer, lane)] = product;
            }
        }
    }
    aux
}

fn sha_segment_terminal_claims_v1() -> ZkX509ShaSegmentTerminalClaimsV1 {
    let mut claims = ZkX509ShaSegmentTerminalClaimsV1 {
        segments: core::array::from_fn(|segment| ZkX509ShaSegmentTerminalV1 {
            segment: u8::try_from(segment).expect("SHA segment fits u8"),
            source_products: [F::ZERO; ZK_X509_SHA_BUS_LANES_V1],
            digest_products: [F::ZERO; ZK_X509_SHA_BUS_LANES_V1],
            rfc_stream_products: [[F::ZERO; ZK_X509_SHA_BUS_LANES_V1];
                SHA_TERMINAL_CLAIM_RFC_STREAMS_V1],
        }),
        ca_calls: core::array::from_fn(|index| {
            let (call, role) =
                zk_x509_sha_ca_call_identity_v1(index).expect("canonical compact-CA call");
            ZkX509ShaCallBoundaryTerminalV1 {
                call,
                role,
                source_start_products: [F::ZERO; ZK_X509_SHA_BUS_LANES_V1],
                digest_start_products: [F::ZERO; ZK_X509_SHA_BUS_LANES_V1],
                source_products: [F::ZERO; ZK_X509_SHA_BUS_LANES_V1],
                digest_products: [F::ZERO; ZK_X509_SHA_BUS_LANES_V1],
            }
        }),
    };
    for claim_index in 0..SHA_TERMINAL_CLAIM_RECORDS_V1 {
        claims
            .set_claim_value_v1(
                claim_index,
                F(1_000 + u64::try_from(claim_index).expect("claim index fits u64")),
            )
            .expect("canonical fixture claim");
    }
    claims
}

fn p256_bus_terminal_claims_v1(signature: usize) -> P256BusTerminalClaimsV1 {
    let family = |family: usize| -> [F; P256_CROSS_TRACE_LANES_V1] {
        core::array::from_fn(|lane| {
            F(10_000
                + u64::try_from(signature * 1_000 + family * 10 + lane)
                    .expect("fixture P-256 bus value fits u64"))
        })
    };
    let value = family(0);
    let arithmetic_copy = family(1);
    let arithmetic_scalar = family(2);
    let window_scalar = family(3);
    P256BusTerminalClaimsV1 {
        value_execution: value,
        value_sorted: value,
        value_arithmetic_copy: arithmetic_copy,
        arithmetic_value_copy: arithmetic_copy,
        arithmetic_scalar,
        window_scalar,
        scalar_bus_arithmetic: arithmetic_scalar,
        scalar_bus_window: window_scalar,
    }
}

fn p256_certificate_terminal_claims_v1(signature: usize) -> ZkX509P256CertificateTerminalClaimsV1 {
    let mut running = [F::ONE; P256_CROSS_TRACE_LANES_V1];
    let cross_sources = core::array::from_fn(|role| {
        let terminal = core::array::from_fn(|lane| {
            F(100_000
                + u64::try_from(signature * 1_000 + role * 10 + lane)
                    .expect("fixture P-256 cross value fits u64"))
        });
        let claim = P256CrossTraceTerminalClaimV1 {
            role: P256_CERTIFICATE_CROSS_ROLES_V1[role],
            start: running,
            terminal,
        };
        running = terminal;
        claim
    });
    ZkX509P256CertificateTerminalClaimsV1 {
        buses: p256_bus_terminal_claims_v1(signature),
        cross_sources,
        sink: running,
    }
}

fn p256_wallet_terminal_claims_v1() -> ZkX509P256WalletTerminalClaimsV1 {
    let signature = P256_X5S1_SIGNATURES_V1 - 1;
    let mut running = [F::ONE; P256_CROSS_TRACE_LANES_V1];
    let cross_sources = core::array::from_fn(|role| {
        let terminal = core::array::from_fn(|lane| {
            F(100_000
                + u64::try_from(signature * 1_000 + role * 10 + lane)
                    .expect("fixture P-256 cross value fits u64"))
        });
        let claim = P256CrossTraceTerminalClaimV1 {
            role: P256_WALLET_CROSS_ROLES_V1[role],
            start: running,
            terminal,
        };
        running = terminal;
        claim
    });
    ZkX509P256WalletTerminalClaimsV1 {
        buses: p256_bus_terminal_claims_v1(signature),
        cross_sources,
        sink: running,
    }
}

fn p256_terminal_claims_v1() -> ZkX509P256TerminalClaimsV1 {
    ZkX509P256TerminalClaimsV1::from_p256_air_terminals_v1(
        core::array::from_fn(p256_certificate_terminal_claims_v1),
        p256_wallet_terminal_claims_v1(),
    )
    .expect("canonical five-signature P-256 AIR terminals")
}

fn canonical_trace_v1() -> ZkX509Rfc5280TraceV1 {
    let fixture = fixture();
    build_zk_x509_rfc5280_trace_v1(
        &fixture.witness.certificate_chain_der,
        &fixture.witness.crl_der,
        ZkX509Rfc5280StatementV1 {
            presentation_not_before_unix_seconds: fixture
                .statement
                .presentation_not_before_unix_seconds,
            presentation_not_after_unix_seconds: fixture
                .statement
                .presentation_not_after_unix_seconds,
            leaf_key_usage: 1,
            leaf_extended_key_usages: vec![ZkX509DerEkuV1::ClientAuthentication],
            crl_number: fixture.crl.crl_number,
            disclosed_attribute_indices: fixture
                .statement
                .disclosed_attributes
                .iter()
                .map(|attribute| attribute.index)
                .collect(),
        },
    )
    .expect("canonical RFC trace")
}

fn neutral_aux_v1() -> ZkX509Rfc5280StarkAuxRowV1 {
    let mut aux = [F::ZERO; ZK_X509_RFC5280_STARK_AUX_WIDTH_V1];
    aux[AUX_DER_BYTE_BEFORE..AUX_PROFILE_LOOKUP_ACCUMULATOR].fill(F::ONE);
    aux[AUX_OUTPUT_PRODUCER_BEFORE..AUX_SERIAL_BYTE_LOOKUP_ACCUMULATOR].fill(F::ONE);
    aux[AUX_GRAMMAR_ORDINAL_SOURCE_BEFORE..ZK_X509_RFC5280_STARK_AUX_WIDTH_V1].fill(F::ONE);
    aux
}

fn normalized_row_v1(
    mut row: ZkX509Rfc5280StarkBaseRowV1,
    fixed: &ZkX509Rfc5280StarkFixedRowV1,
) -> ZkX509Rfc5280StarkBaseRowV1 {
    populate_degree_normalization_helpers_v1(&mut row, fixed);
    row
}

fn serial_comparator_aux_v1(
    current: &ZkX509Rfc5280StarkBaseRowV1,
) -> (ZkX509Rfc5280StarkAuxRowV1, ZkX509Rfc5280StarkAuxRowV1) {
    let challenges = challenges_v1();
    let mut current_aux = neutral_aux_v1();
    let mut next_aux = neutral_aux_v1();
    for lane in 0..ZK_X509_RFC5280_STARK_BUS_LANES_V1 {
        let factor = normalized_copy_factor_v1(current, lane, challenges);
        let after = F::ONE.add(current[BASE_COPY_CONSUMER_ACTIVE].mul(factor.sub(F::ONE)));
        current_aux[AUX_SERIAL_CONSUMER_AFTER + lane] = after;
        next_aux[AUX_SERIAL_CONSUMER_BEFORE + lane] = after;
    }
    (current_aux, next_aux)
}

fn serial_source_aux_v1(
    current: &ZkX509Rfc5280StarkBaseRowV1,
    challenges: ZkX509Rfc5280StarkChallengesV1,
) -> (ZkX509Rfc5280StarkAuxRowV1, ZkX509Rfc5280StarkAuxRowV1) {
    let mut current_aux = neutral_aux_v1();
    let mut next_aux = neutral_aux_v1();
    for lane in 0..ZK_X509_RFC5280_STARK_BUS_LANES_V1 {
        let factor = normalized_copy_factor_v1(current, lane, challenges);
        let source = F::ONE.add(current[BASE_COPY_SOURCE_ACTIVE].mul(factor.sub(F::ONE)));
        current_aux[AUX_SERIAL_SOURCE_AFTER + lane] = source;
        next_aux[AUX_SERIAL_SOURCE_BEFORE + lane] = source;

        if current[BASE_IS_WRITE] == F::ONE {
            let factor = serial_byte_lookup_factor_v1(
                current[BASE_DOCUMENT],
                current[BASE_ADDRESS],
                current[SERIAL_SOURCE_QUERY_VALUE],
                lane,
                challenges,
            );
            if factor == F::ZERO {
                current_aux[AUX_SERIAL_BYTE_QUERY_ZERO + lane] = F::ONE;
                next_aux[AUX_SERIAL_BYTE_ZERO_ACCUMULATOR + lane] = F::ZERO.sub(F::ONE);
            } else {
                let inverse = factor.inv().expect("nonzero byte lookup factor");
                current_aux[AUX_SERIAL_BYTE_QUERY_INVERSE + lane] = inverse;
                next_aux[AUX_SERIAL_BYTE_LOOKUP_ACCUMULATOR + lane] = F::ZERO.sub(inverse);
            }
        }
        let node_factor = serial_node_lookup_factor_v1(current, lane, challenges);
        if node_factor == F::ZERO {
            current_aux[AUX_SERIAL_NODE_QUERY_ZERO + lane] = F::ONE;
            next_aux[AUX_SERIAL_NODE_ZERO_ACCUMULATOR + lane] = F::ZERO.sub(F::ONE);
        } else {
            let node_inverse = node_factor.inv().expect("nonzero node lookup factor");
            current_aux[AUX_SERIAL_NODE_QUERY_INVERSE + lane] = node_inverse;
            next_aux[AUX_SERIAL_NODE_LOOKUP_ACCUMULATOR + lane] = F::ZERO.sub(node_inverse);
        }
    }
    (current_aux, next_aux)
}

fn serial_source_fixture_v1(logical_id: u16, magnitude: &[u8]) -> ZkX509Rfc5280SerialSourceV1 {
    let sign_padding = magnitude[0] & 0x80 != 0;
    let mut encoded = Vec::new();
    if sign_padding {
        encoded.push(0);
    }
    encoded.extend_from_slice(magnitude);
    let content_start = 100_u16;
    let content_end = content_start + u16::try_from(encoded.len()).expect("fixture length");
    let (document, role, role_instance) = if logical_id == 0 {
        (0, ZkX509Rfc5280GrammarRoleV1::CertificateSerial, 0)
    } else {
        (
            2,
            ZkX509Rfc5280GrammarRoleV1::CrlEntrySerial,
            logical_id - 1,
        )
    };
    ZkX509Rfc5280SerialSourceV1 {
        logical_id,
        node: ZkX509Rfc5280NodeProvenanceV1 {
            document,
            node: 7 + logical_id,
            parent_node: 2,
            child_ordinal: 1,
            start: 98,
            content_start,
            content_end,
            depth: 2,
            tag_class: 0,
            constructed: false,
            tag_number: 2,
            role,
            role_instance,
        },
        frame: serial_frame_v1(magnitude).expect("fixture frame"),
        encoded_contents: encoded
            .into_iter()
            .enumerate()
            .map(|(offset, value)| ZkX509Rfc5280SourceCellV1 {
                document,
                address: content_start + u16::try_from(offset).expect("fixture offset"),
                value,
            })
            .collect(),
    }
}

fn maximum_private_shape_v1() -> ZkX509Rfc5280StarkPrivateShapeV1 {
    let mut embedded_lengths = [0_u16; ZK_X509_DER_AIR_MAX_EMBEDDED_DOCUMENTS_V1];
    embedded_lengths[..14].fill(1_092);
    embedded_lengths[14] = 1_096;
    ZkX509Rfc5280StarkPrivateShapeV1 {
        chain_depth: 3,
        certificate_slot_2_active: F::ONE,
        top_document_count: 4,
        top_document_lengths: [4_096; ZK_X509_DER_AIR_MAX_DOCUMENTS_V1],
        top_node_counts: [2_048; ZK_X509_DER_AIR_MAX_DOCUMENTS_V1],
        embedded_document_count: 15,
        embedded_document_lengths: embedded_lengths,
        embedded_node_counts: [2_048; ZK_X509_DER_AIR_MAX_EMBEDDED_DOCUMENTS_V1],
        crl_entries: 64,
        disclosed_attributes: 4,
        embedded_copy_rows: 16_384,
        grammar_rows: u32::try_from(
            ZK_X509_RFC5280_GRAMMAR_RULE_COUNT_V1 + MAX_SOURCE_NODES_V1 - MAX_SOURCE_DOCUMENTS_V1,
        )
        .expect("grammar row bound fits u32"),
        fixed_byte_rows: 16_384,
        equality_rows: 0,
        decimal_rows: 1_024,
        calendar_rows: 72 * CALENDAR_COPY_PHASES_V1 as u32,
        relation_rows: 1_024,
        bit_flag_rows: 256,
        serial_source_rows: u32::try_from(MAX_SERIAL_SOURCE_ROWS_V1)
            .expect("serial source bound fits u32"),
        serial_rows: u32::try_from(MAX_SERIAL_COMPARISON_PHYSICAL_ROWS_V1)
            .expect("serial bound fits u32"),
        range_rows: 8_192,
        semantic_source_rows: 14_024,
        semantic_consumer_rows: 14_024,
        output_producer_rows: 22_705,
        output_consumer_rows: 22_705,
        io_channels: 1,
    }
}

fn refresh_private_shape_derived_rows_v1(shape: &mut ZkX509Rfc5280StarkPrivateShapeV1) {
    let top_count = usize::from(shape.top_document_count);
    let embedded_count = usize::from(shape.embedded_document_count);
    shape.grammar_rows = u32::try_from(
        shape
            .source_nodes()
            .expect("fixture source-node count")
            .checked_sub(top_count + embedded_count)
            .and_then(|rows| rows.checked_add(ZK_X509_RFC5280_GRAMMAR_RULE_COUNT_V1))
            .expect("fixture grammar rows"),
    )
    .expect("fixture grammar rows fit");
    shape.calendar_rows = u32::try_from(
        (2 * usize::from(shape.chain_depth) + 2 + usize::from(shape.crl_entries))
            * CALENDAR_COPY_PHASES_V1,
    )
    .expect("fixture calendar rows fit");
    let serial_rows = serial_comparison_rows_v1(usize::from(shape.crl_entries));
    shape.serial_source_rows =
        u32::try_from(serial_rows * 2).expect("fixture serial-source rows fit");
    shape.serial_rows =
        u32::try_from(serial_rows * SERIAL_COMPARISON_PHASES_V1).expect("fixture serial rows fit");
}

#[test]
fn exact_private_maximum_and_fixed_public_geometry_fit_log19() {
    let descriptor: [u8; 32] = Sha256::digest(ZK_X509_RFC5280_STARK_DESCRIPTOR_V1).into();
    assert_eq!(descriptor, ZK_X509_RFC5280_STARK_DESCRIPTOR_SHA256_V1);
    assert!(
        ZK_X509_RFC5280_STARK_DESCRIPTOR_V1.ends_with(b":standalone-activation=not-applicable")
    );
    let shape = maximum_private_shape_v1();
    shape.validate().expect("exact conservative maximum");
    assert_eq!(MAX_OUTPUT_EVENT_ROWS_V1, 45_410);
    assert_eq!(MAX_ACTIVE_ROWS_V1, 238_481);
    assert_eq!(FIXED_NON_PADDING_ROWS_V1, 292_420);
    assert_eq!(
        shape.active_rows().expect("active rows"),
        MAX_ACTIVE_ROWS_V1
    );
    assert!(MAX_ACTIVE_ROWS_V1 < ZK_X509_RFC5280_STARK_TRACE_SIZE_V1);
    let schedule =
        compile_zk_x509_rfc5280_stark_fixed_schedule_v1(ZkX509Rfc5280StarkShapeV1::default())
            .expect("schedule");
    assert_eq!(
        schedule.counts.iter().sum::<usize>(),
        ZK_X509_RFC5280_STARK_TRACE_SIZE_V1
    );

    let mut overflow = shape;
    overflow.output_producer_rows = 22_706;
    assert_eq!(
        usize::try_from(overflow.output_producer_rows).expect("fits")
            + usize::try_from(overflow.output_consumer_rows).expect("fits"),
        45_411
    );
    assert!(overflow.validate().is_err());
}

#[test]
fn certificate_extension_grammar_accepts_only_closed_profile_cardinalities() {
    let extension = ZkX509Rfc5280NodeProvenanceV1 {
        document: 0,
        node: 1,
        parent_node: 0,
        child_ordinal: 0,
        start: 0,
        content_start: 2,
        content_end: 4,
        depth: 1,
        tag_class: 0,
        constructed: true,
        tag_number: 16,
        role: ZkX509Rfc5280GrammarRoleV1::CertificateExtension,
        role_instance: 0,
    };
    let parent_role = ZkX509Rfc5280GrammarRoleV1::CertificateExtensions as u16;
    let four = grammar_rule_index_for_node_v1(extension, parent_role, 0, 4)
        .expect("CA certificate has four mandatory extensions");
    let five = grammar_rule_index_for_node_v1(extension, parent_role, 0, 5)
        .expect("leaf certificate adds the required EKU extension");
    assert_ne!(four, five);
    for unsupported_count in [0, 1, 2, 3, 6, u16::MAX] {
        assert_eq!(
            grammar_rule_index_for_node_v1(extension, parent_role, 0, unsupported_count),
            Err(ZkX509Rfc5280StarkErrorV1::Grammar),
            "extension count {unsupported_count} is outside the closed profile"
        );
    }
}

#[test]
fn x5r1_terminal_claim_codec_and_final_row_replay_reject_every_malleation() {
    let claims = nontrivial_terminal_claims_v1();
    let encoded = claims.encode_x5r1_v1().expect("canonical X5R1 claims");
    assert_eq!(encoded.len(), 1_420);
    assert_eq!(&encoded[..4], b"X5R1");
    assert_eq!(
        ZkX509Rfc5280StarkTerminalClaimsV1::decode_x5r1_v1(&encoded),
        Ok(claims)
    );

    for length in 0..encoded.len() {
        assert_eq!(
            ZkX509Rfc5280StarkTerminalClaimsV1::decode_x5r1_v1(&encoded[..length]),
            Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim),
            "truncated X5R1 length {length} is rejected"
        );
    }
    let mut trailing = encoded.to_vec();
    trailing.push(0);
    assert_eq!(
        ZkX509Rfc5280StarkTerminalClaimsV1::decode_x5r1_v1(&trailing),
        Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
    );
    for byte in 0..RFC5280_TERMINAL_CLAIM_HEADER_BYTES_V1 {
        let mut changed = encoded;
        changed[byte] ^= 1;
        assert_eq!(
            ZkX509Rfc5280StarkTerminalClaimsV1::decode_x5r1_v1(&changed),
            Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim),
            "header byte {byte} is canonical"
        );
    }

    let final_aux = terminal_aux_v1(claims);
    assert!(
        replay_zk_x509_rfc5280_terminal_claims_v1(F::ONE, &final_aux, &encoded)
            .expect("verifier terminal replay")
            .iter()
            .all(|residue| *residue == F::ZERO)
    );

    for claim_index in 0..RFC5280_TERMINAL_CLAIM_RECORDS_V1 {
        let start = RFC5280_TERMINAL_CLAIM_HEADER_BYTES_V1
            + claim_index * RFC5280_TERMINAL_CLAIM_RECORD_BYTES_V1;
        for field_byte in 0..8 {
            let field = ["family", "address", "lane", "endpoint"][field_byte / 2];
            let mut wrong_address = encoded;
            wrong_address[start + field_byte] ^= 0x40;
            assert_eq!(
                ZkX509Rfc5280StarkTerminalClaimsV1::decode_x5r1_v1(&wrong_address),
                Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim),
                "claim {claim_index} {field} cannot be omitted, reordered, or duplicated"
            );
        }
        let mut noncanonical = encoded;
        noncanonical[start + 8..start + RFC5280_TERMINAL_CLAIM_RECORD_BYTES_V1]
            .copy_from_slice(&GOLDILOCKS_MODULUS_V1.to_be_bytes());
        assert_eq!(
            ZkX509Rfc5280StarkTerminalClaimsV1::decode_x5r1_v1(&noncanonical),
            Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim),
            "claim {claim_index} rejects the modulus alias"
        );

        let mut changed_claim = encoded;
        let raw = u64::from_be_bytes(
            changed_claim[start + 8..start + RFC5280_TERMINAL_CLAIM_RECORD_BYTES_V1]
                .try_into()
                .expect("fixed claim record"),
        );
        changed_claim[start + 8..start + RFC5280_TERMINAL_CLAIM_RECORD_BYTES_V1]
            .copy_from_slice(&(raw + 1).to_be_bytes());
        match replay_zk_x509_rfc5280_terminal_claims_v1(F::ONE, &final_aux, &changed_claim) {
            Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim) => {}
            Ok(residues) => assert!(
                residues.iter().any(|residue| *residue != F::ZERO),
                "canonical mutation of claim {claim_index} remains AIR-bound"
            ),
            Err(error) => panic!("unexpected claim {claim_index} replay error: {error:?}"),
        }
    }

    for claim_index in 0..RFC5280_TERMINAL_CLAIM_RECORDS_V1 - 1 {
        let first = RFC5280_TERMINAL_CLAIM_HEADER_BYTES_V1
            + claim_index * RFC5280_TERMINAL_CLAIM_RECORD_BYTES_V1;
        let second = first + RFC5280_TERMINAL_CLAIM_RECORD_BYTES_V1;
        let mut reordered = encoded;
        for byte in 0..RFC5280_TERMINAL_CLAIM_RECORD_BYTES_V1 {
            reordered.swap(first + byte, second + byte);
        }
        assert_eq!(
            ZkX509Rfc5280StarkTerminalClaimsV1::decode_x5r1_v1(&reordered),
            Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim),
            "adjacent records {claim_index} and {} cannot be reordered",
            claim_index + 1
        );

        let mut duplicated = encoded;
        let first_record: [u8; RFC5280_TERMINAL_CLAIM_RECORD_BYTES_V1] = duplicated
            [first..first + RFC5280_TERMINAL_CLAIM_RECORD_BYTES_V1]
            .try_into()
            .expect("fixed X5R1 record");
        duplicated[second..second + RFC5280_TERMINAL_CLAIM_RECORD_BYTES_V1]
            .copy_from_slice(&first_record);
        assert_eq!(
            ZkX509Rfc5280StarkTerminalClaimsV1::decode_x5r1_v1(&duplicated),
            Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim),
            "record {claim_index} cannot replace record {}",
            claim_index + 1
        );
    }

    for claim_index in 0..RFC5280_TERMINAL_CLAIM_RECORDS_V1 {
        let mut changed_aux = final_aux;
        let auxiliary_column = if claim_index < RFC5280_AGGREGATE_TERMINAL_CLAIM_RECORDS_V1 {
            let relation_index = claim_index / ZK_X509_RFC5280_STARK_BUS_LANES_V1;
            let lane = claim_index % ZK_X509_RFC5280_STARK_BUS_LANES_V1;
            RFC5280_TERMINAL_CLAIM_RELATIONS_V1[relation_index].2 + lane
        } else {
            let local = claim_index - RFC5280_AGGREGATE_TERMINAL_CLAIM_RECORDS_V1;
            let role_index =
                local / (OUTPUT_ENDPOINT_COUNT_V1 * ZK_X509_RFC5280_STARK_BUS_LANES_V1);
            let endpoint_lane =
                local % (OUTPUT_ENDPOINT_COUNT_V1 * ZK_X509_RFC5280_STARK_BUS_LANES_V1);
            let consumer = endpoint_lane / ZK_X509_RFC5280_STARK_BUS_LANES_V1
                == output_endpoint_index_v1(true);
            let lane = endpoint_lane % ZK_X509_RFC5280_STARK_BUS_LANES_V1;
            output_role_aux_column_v1(role_index, consumer, lane)
        };
        changed_aux[auxiliary_column] = changed_aux[auxiliary_column].add(F::ONE);
        assert_eq!(
            evaluate_zk_x509_rfc5280_terminal_claim_residues_v1(F::ONE, &changed_aux, claims,)
                .expect("canonical claims")
                .iter()
                .filter(|residue| **residue != F::ZERO)
                .count(),
            1,
            "claim {claim_index} has one independent final-row AIR binding"
        );
    }

    let mut nonidentity_reserved = claims;
    nonidentity_reserved.relations[2][0] = F(2);
    assert_eq!(
        nonidentity_reserved.encode_x5r1_v1(),
        Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
    );
    assert_eq!(
        evaluate_zk_x509_rfc5280_terminal_claim_residues_v1(
            F::ONE,
            &final_aux,
            nonidentity_reserved,
        ),
        Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
    );
    assert_eq!(
        ZkX509Rfc5280StarkTerminalClaimsV1::claim_address_v1(RFC5280_TERMINAL_CLAIM_RECORDS_V1,),
        None
    );
    assert_eq!(
        claims.claim_value_v1(RFC5280_TERMINAL_CLAIM_RECORDS_V1),
        None
    );
    let mut out_of_range = claims;
    assert_eq!(
        out_of_range.set_claim_value_v1(RFC5280_TERMINAL_CLAIM_RECORDS_V1, F::ZERO,),
        Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
    );
}

#[test]
fn rfc_role_air_bindings_reject_one_sided_coordinated_and_compensating_mutations() {
    let claims = nontrivial_terminal_claims_v1();
    let final_aux = terminal_aux_v1(claims);

    let mut one_sided = claims;
    one_sided.output_roles[0].producer_products[0] =
        one_sided.output_roles[0].producer_products[0].add(F::ONE);
    assert_eq!(
        one_sided.validate_v1(),
        Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
    );

    let mut coordinated = claims;
    coordinated.output_roles[0].producer_products[0] =
        coordinated.output_roles[0].producer_products[0].add(F::ONE);
    recompute_output_aggregates_v1(&mut coordinated);
    coordinated
        .validate_v1()
        .expect("internally consistent decomposition");
    assert_eq!(
        evaluate_zk_x509_rfc5280_terminal_claim_residues_v1(F::ONE, &final_aux, coordinated,)
            .expect("canonical coordinated claims")
            .iter()
            .filter(|residue| **residue != F::ZERO)
            .count(),
        2,
        "the aggregate and independently committed role product both reject the mutation"
    );

    let multiplier = F(7);
    let inverse = multiplier.inv().expect("nonzero Goldilocks multiplier");
    let mut compensating = claims;
    compensating.output_roles[0].consumer_products[2] =
        compensating.output_roles[0].consumer_products[2].mul(multiplier);
    compensating.output_roles[1].consumer_products[2] =
        compensating.output_roles[1].consumer_products[2].mul(inverse);
    compensating
        .validate_v1()
        .expect("the compensating decomposition preserves its aggregate");
    assert_eq!(compensating.relations[5], claims.relations[5]);
    assert_eq!(
        evaluate_zk_x509_rfc5280_terminal_claim_residues_v1(F::ONE, &final_aux, compensating,)
            .expect("canonical compensating claims")
            .iter()
            .filter(|residue| **residue != F::ZERO)
            .count(),
        2,
        "two independently committed role products defeat inverse cancellation"
    );

    let mut wrong_role = claims;
    wrong_role.output_roles[0].role = ZkX509Rfc5280OutputRoleV1::CertificateSlotActive;
    assert_eq!(
        wrong_role.validate_v1(),
        Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
    );

    let slot_index = output_role_index_v1(ZkX509Rfc5280OutputRoleV1::CertificateSlotActive);
    let mut optional_shape_substitution = claims;
    for consumer in [false, true] {
        let first = if consumer {
            optional_shape_substitution.output_roles[0].consumer_products
        } else {
            optional_shape_substitution.output_roles[0].producer_products
        };
        let slot = if consumer {
            optional_shape_substitution.output_roles[slot_index].consumer_products
        } else {
            optional_shape_substitution.output_roles[slot_index].producer_products
        };
        if consumer {
            optional_shape_substitution.output_roles[0].consumer_products = slot;
            optional_shape_substitution.output_roles[slot_index].consumer_products = first;
        } else {
            optional_shape_substitution.output_roles[0].producer_products = slot;
            optional_shape_substitution.output_roles[slot_index].producer_products = first;
        }
    }
    optional_shape_substitution
        .validate_v1()
        .expect("role-product swap preserves only aggregate decomposition");
    assert!(
        evaluate_zk_x509_rfc5280_terminal_claim_residues_v1(
            F::ONE,
            &final_aux,
            optional_shape_substitution,
        )
        .expect("canonical optional-shape substitution")
        .iter()
        .filter(|residue| **residue != F::ZERO)
        .count()
            >= 8,
        "CertificateSlotActive cannot be substituted for another fixed role"
    );
}

#[test]
fn der_rfc_terminal_validator_rejects_every_cross_adapter_mismatch() {
    let claims = nontrivial_terminal_claims_v1();
    let der = ZkX509DerStarkTerminalClaimsV1 {
        input_byte: claims.der_input_byte_products_v1(),
        node: claims.der_node_products_v1(),
    };
    validate_zk_x509_der_rfc_terminal_equalities_v1(der, claims)
        .expect("canonical DER-to-RFC boundary");

    for lane in 0..ZK_X509_RFC5280_STARK_BUS_LANES_V1 {
        let mut wrong_der_byte = der;
        wrong_der_byte.input_byte[lane] = wrong_der_byte.input_byte[lane].add(F::ONE);
        assert_eq!(
            validate_zk_x509_der_rfc_terminal_equalities_v1(wrong_der_byte, claims),
            Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
        );
        let mut wrong_der_node = der;
        wrong_der_node.node[lane] = wrong_der_node.node[lane].add(F::ONE);
        assert_eq!(
            validate_zk_x509_der_rfc_terminal_equalities_v1(wrong_der_node, claims),
            Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
        );
        for relation in [0, 1] {
            let mut wrong_rfc = claims;
            wrong_rfc.relations[relation][lane] = wrong_rfc.relations[relation][lane].add(F::ONE);
            assert_eq!(
                validate_zk_x509_der_rfc_terminal_equalities_v1(der, wrong_rfc),
                Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
            );
        }
    }

    let mut noncanonical_der = der;
    noncanonical_der.input_byte[0] = F(GOLDILOCKS_MODULUS_V1);
    assert_eq!(
        validate_zk_x509_der_rfc_terminal_equalities_v1(noncanonical_der, claims),
        Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
    );

    let mut coordinated_der = der;
    let mut coordinated_rfc = claims;
    coordinated_der.node[1] = coordinated_der.node[1].add(F::ONE);
    coordinated_rfc.relations[1][1] = coordinated_rfc.relations[1][1].add(F::ONE);
    validate_zk_x509_der_rfc_terminal_equalities_v1(coordinated_der, coordinated_rfc)
        .expect("the pure equality sees the coordinated value");
    assert_eq!(
        evaluate_zk_x509_rfc5280_terminal_claim_residues_v1(
            F::ONE,
            &terminal_aux_v1(claims),
            coordinated_rfc,
        )
        .expect("canonical coordinated DER/RFC claim")
        .iter()
        .filter(|residue| **residue != F::ZERO)
        .count(),
        1,
        "the RFC side remains independently bound to its committed source rows"
    );
}

#[test]
fn x5q1_sha_segment_terminal_frame_is_exact_typed_and_independently_replayed() {
    let claims = sha_segment_terminal_claims_v1();
    let encoded = claims.encode_x5q1_v1().expect("canonical X5Q1 claims");
    assert_eq!(encoded.len(), 4_876);
    assert_eq!(&encoded[..4], b"X5Q1");
    assert_eq!(
        ZkX509ShaSegmentTerminalClaimsV1::decode_x5q1_v1(&encoded),
        Ok(claims)
    );
    assert_eq!(
        ZkX509ShaSegmentTerminalClaimsV1::from_sha_air_terminals_v1(
            claims.segments,
            claims.ca_calls,
        ),
        Ok(claims)
    );
    assert!(
        replay_zk_x509_sha_segment_terminal_claims_v1(claims.segments, claims.ca_calls, &encoded,)
            .expect("verifier X5Q1 replay")
            .iter()
            .all(|residue| *residue == F::ZERO)
    );

    for length in 0..encoded.len() {
        assert_eq!(
            ZkX509ShaSegmentTerminalClaimsV1::decode_x5q1_v1(&encoded[..length]),
            Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim),
            "truncated length {length} is rejected"
        );
    }
    let mut trailing = encoded.to_vec();
    trailing.push(0);
    assert_eq!(
        ZkX509ShaSegmentTerminalClaimsV1::decode_x5q1_v1(&trailing),
        Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
    );
    for byte in 0..SHA_TERMINAL_CLAIM_HEADER_BYTES_V1 {
        let mut changed = encoded;
        changed[byte] ^= 1;
        assert_eq!(
            ZkX509ShaSegmentTerminalClaimsV1::decode_x5q1_v1(&changed),
            Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim),
            "header byte {byte} is fixed"
        );
    }

    for claim_index in 0..SHA_TERMINAL_CLAIM_RECORDS_V1 {
        let start =
            SHA_TERMINAL_CLAIM_HEADER_BYTES_V1 + claim_index * SHA_TERMINAL_CLAIM_RECORD_BYTES_V1;
        for field_byte in start..start + 8 {
            let mut changed = encoded;
            changed[field_byte] ^= 1;
            assert_eq!(
                ZkX509ShaSegmentTerminalClaimsV1::decode_x5q1_v1(&changed),
                Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim),
                "claim {claim_index} typed-address byte {field_byte} is fixed"
            );
        }

        let mut noncanonical = encoded;
        noncanonical[start + 8..start + SHA_TERMINAL_CLAIM_RECORD_BYTES_V1]
            .copy_from_slice(&GOLDILOCKS_MODULUS_V1.to_be_bytes());
        assert_eq!(
            ZkX509ShaSegmentTerminalClaimsV1::decode_x5q1_v1(&noncanonical),
            Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim),
            "claim {claim_index} rejects the modulus alias"
        );

        let mut false_claim = encoded;
        let raw = u64::from_be_bytes(
            false_claim[start + 8..start + SHA_TERMINAL_CLAIM_RECORD_BYTES_V1]
                .try_into()
                .expect("fixed SHA claim"),
        );
        false_claim[start + 8..start + SHA_TERMINAL_CLAIM_RECORD_BYTES_V1]
            .copy_from_slice(&(raw + 1).to_be_bytes());
        let residues = replay_zk_x509_sha_segment_terminal_claims_v1(
            claims.segments,
            claims.ca_calls,
            &false_claim,
        )
        .expect("canonical but false SHA claim parses");
        assert_eq!(
            residues
                .iter()
                .filter(|residue| **residue != F::ZERO)
                .count(),
            1,
            "claim {claim_index} has one independent verifier equality"
        );
    }

    let first = SHA_TERMINAL_CLAIM_HEADER_BYTES_V1;
    let second = first + SHA_TERMINAL_CLAIM_RECORD_BYTES_V1;
    let mut reordered = encoded;
    let first_record = reordered[first..first + SHA_TERMINAL_CLAIM_RECORD_BYTES_V1].to_vec();
    let second_record = reordered[second..second + SHA_TERMINAL_CLAIM_RECORD_BYTES_V1].to_vec();
    reordered[first..first + SHA_TERMINAL_CLAIM_RECORD_BYTES_V1].copy_from_slice(&second_record);
    reordered[second..second + SHA_TERMINAL_CLAIM_RECORD_BYTES_V1].copy_from_slice(&first_record);
    assert_eq!(
        ZkX509ShaSegmentTerminalClaimsV1::decode_x5q1_v1(&reordered),
        Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
    );
    let mut duplicated = encoded;
    duplicated[second..second + SHA_TERMINAL_CLAIM_RECORD_BYTES_V1].copy_from_slice(&first_record);
    assert_eq!(
        ZkX509ShaSegmentTerminalClaimsV1::decode_x5q1_v1(&duplicated),
        Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
    );

    for segment in 0..ZK_X509_SHA_SEGMENT_COUNT_V1 {
        let mut wrong_segment = claims;
        wrong_segment.segments[segment].segment ^= 1;
        assert_eq!(
            wrong_segment.encode_x5q1_v1(),
            Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
        );
    }
    for claim_index in 0..SHA_TERMINAL_CLAIM_RECORDS_V1 {
        let mut noncanonical = claims;
        noncanonical
            .set_claim_value_v1(claim_index, F(GOLDILOCKS_MODULUS_V1))
            .expect("bounded claim address");
        assert_eq!(
            noncanonical.encode_x5q1_v1(),
            Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim),
            "claim {claim_index} is validated before encoding"
        );
    }

    let mut extremes = claims;
    for claim_index in 0..SHA_TERMINAL_CLAIM_RECORDS_V1 {
        extremes
            .set_claim_value_v1(
                claim_index,
                if claim_index % 2 == 0 {
                    F::ZERO
                } else {
                    F(GOLDILOCKS_MODULUS_V1 - 1)
                },
            )
            .expect("bounded claim address");
    }
    let extremes_encoded = extremes.encode_x5q1_v1().expect("canonical field extremes");
    assert_eq!(
        ZkX509ShaSegmentTerminalClaimsV1::decode_x5q1_v1(&extremes_encoded),
        Ok(extremes)
    );

    let mut malformed_committed = claims.segments;
    malformed_committed[0].segment = 1;
    assert_eq!(
        evaluate_zk_x509_sha_segment_terminal_claim_residues_v1(
            malformed_committed,
            claims.ca_calls,
            claims,
        ),
        Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
    );
    let mut noncanonical_committed = claims.segments;
    noncanonical_committed[3].rfc_stream_products[3][3] = F(GOLDILOCKS_MODULUS_V1);
    assert_eq!(
        evaluate_zk_x509_sha_segment_terminal_claim_residues_v1(
            noncanonical_committed,
            claims.ca_calls,
            claims,
        ),
        Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
    );
    assert_eq!(
        ZkX509ShaSegmentTerminalClaimsV1::claim_address_v1(SHA_TERMINAL_CLAIM_RECORDS_V1),
        None
    );
    assert_eq!(claims.claim_value_v1(SHA_TERMINAL_CLAIM_RECORDS_V1), None);
}

#[test]
fn x5v1_p256_terminal_frame_is_exact_typed_and_independently_replayed() {
    let claims = p256_terminal_claims_v1();
    let encoded = claims.encode_x5v1_v1().expect("canonical X5V1 claims");
    assert_eq!(encoded.len(), 5_580);
    assert_eq!(&encoded[..4], b"X5V1");
    assert_eq!(
        ZkX509P256TerminalClaimsV1::claim_address_v1(0),
        Some((0, 0, 0, 0))
    );
    assert_eq!(
        ZkX509P256TerminalClaimsV1::claim_address_v1(31),
        Some((0, 7, 3, 0))
    );
    assert_eq!(
        ZkX509P256TerminalClaimsV1::claim_address_v1(32),
        Some((0, 8, 0, P256_TERMINAL_CROSS_START_V1))
    );
    assert_eq!(
        ZkX509P256TerminalClaimsV1::claim_address_v1(36),
        Some((0, 8, 0, P256_TERMINAL_CROSS_TERMINAL_V1))
    );
    assert_eq!(
        ZkX509P256TerminalClaimsV1::claim_address_v1(64),
        Some((0, P256_TERMINAL_SINK_FAMILY_V1, 0, 0))
    );
    assert_eq!(
        ZkX509P256TerminalClaimsV1::claim_address_v1(68),
        Some((1, 0, 0, 0))
    );
    assert_eq!(
        ZkX509P256TerminalClaimsV1::claim_address_v1(272),
        Some((4, 0, 0, 0))
    );
    assert_eq!(
        ZkX509P256TerminalClaimsV1::claim_address_v1(336),
        Some((4, 12, 0, P256_TERMINAL_CROSS_START_V1))
    );
    assert_eq!(
        ZkX509P256TerminalClaimsV1::claim_address_v1(344),
        Some((4, P256_TERMINAL_SINK_FAMILY_V1, 0, 0))
    );
    assert_eq!(
        ZkX509P256TerminalClaimsV1::claim_address_v1(347),
        Some((4, P256_TERMINAL_SINK_FAMILY_V1, 3, 0))
    );
    assert_eq!(
        ZkX509P256TerminalClaimsV1::decode_x5v1_v1(&encoded),
        Ok(claims)
    );
    assert_eq!(
        ZkX509P256TerminalClaimsV1::from_p256_air_terminals_v1(
            claims.certificate_or_crl,
            claims.wallet,
        ),
        Ok(claims)
    );
    assert!(
        replay_zk_x509_p256_terminal_claims_v1(claims, &encoded)
            .expect("verifier X5V1 replay")
            .iter()
            .all(|residue| *residue == F::ZERO)
    );

    for length in 0..encoded.len() {
        assert_eq!(
            ZkX509P256TerminalClaimsV1::decode_x5v1_v1(&encoded[..length]),
            Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim),
            "truncated length {length} is rejected"
        );
    }
    let mut trailing = encoded.to_vec();
    trailing.push(0);
    assert_eq!(
        ZkX509P256TerminalClaimsV1::decode_x5v1_v1(&trailing),
        Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
    );
    for byte in 0..P256_TERMINAL_CLAIM_HEADER_BYTES_V1 {
        let mut changed = encoded;
        changed[byte] ^= 1;
        assert_eq!(
            ZkX509P256TerminalClaimsV1::decode_x5v1_v1(&changed),
            Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim),
            "header byte {byte} is fixed"
        );
    }

    for claim_index in 0..P256_TERMINAL_CLAIM_RECORDS_V1 {
        let start =
            P256_TERMINAL_CLAIM_HEADER_BYTES_V1 + claim_index * P256_TERMINAL_CLAIM_RECORD_BYTES_V1;
        for field_byte in start..start + 8 {
            let mut changed = encoded;
            changed[field_byte] ^= 1;
            assert_eq!(
                ZkX509P256TerminalClaimsV1::decode_x5v1_v1(&changed),
                Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim),
                "claim {claim_index} typed-address byte {field_byte} is fixed"
            );
        }

        for alias in [GOLDILOCKS_MODULUS_V1, GOLDILOCKS_MODULUS_V1 + 1, u64::MAX] {
            let mut noncanonical = encoded;
            noncanonical[start + 8..start + P256_TERMINAL_CLAIM_RECORD_BYTES_V1]
                .copy_from_slice(&alias.to_be_bytes());
            assert_eq!(
                ZkX509P256TerminalClaimsV1::decode_x5v1_v1(&noncanonical),
                Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim),
                "claim {claim_index} rejects noncanonical field alias {alias}"
            );
        }

        let mut false_claim = encoded;
        let raw = u64::from_be_bytes(
            false_claim[start + 8..start + P256_TERMINAL_CLAIM_RECORD_BYTES_V1]
                .try_into()
                .expect("fixed P-256 claim"),
        );
        false_claim[start + 8..start + P256_TERMINAL_CLAIM_RECORD_BYTES_V1]
            .copy_from_slice(&(raw + 1).to_be_bytes());
        let residues = replay_zk_x509_p256_terminal_claims_v1(claims, &false_claim)
            .expect("canonical but false P-256 claim parses");
        assert_eq!(
            residues
                .iter()
                .filter(|residue| **residue != F::ZERO)
                .count(),
            1,
            "claim {claim_index} has one independent verifier equality"
        );
    }

    let first = P256_TERMINAL_CLAIM_HEADER_BYTES_V1;
    let second = first + P256_TERMINAL_CLAIM_RECORD_BYTES_V1;
    let mut reordered = encoded;
    let first_record = reordered[first..first + P256_TERMINAL_CLAIM_RECORD_BYTES_V1].to_vec();
    let second_record = reordered[second..second + P256_TERMINAL_CLAIM_RECORD_BYTES_V1].to_vec();
    reordered[first..first + P256_TERMINAL_CLAIM_RECORD_BYTES_V1].copy_from_slice(&second_record);
    reordered[second..second + P256_TERMINAL_CLAIM_RECORD_BYTES_V1].copy_from_slice(&first_record);
    assert_eq!(
        ZkX509P256TerminalClaimsV1::decode_x5v1_v1(&reordered),
        Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
    );
    let mut duplicated = encoded;
    duplicated[second..second + P256_TERMINAL_CLAIM_RECORD_BYTES_V1].copy_from_slice(&first_record);
    assert_eq!(
        ZkX509P256TerminalClaimsV1::decode_x5v1_v1(&duplicated),
        Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
    );

    for signature in 0..P256_X5S1_CERTIFICATE_OR_CRL_SIGNATURES_V1 {
        for role in 0..P256_TERMINAL_CERTIFICATE_CROSS_SOURCES_V1 {
            let mut wrong_role = claims;
            wrong_role.certificate_or_crl[signature].cross_sources[role].role =
                P256CrossTraceTerminalRoleV1::WalletLowS;
            assert_eq!(
                wrong_role.encode_x5v1_v1(),
                Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim),
                "certificate signature {signature} cross role {role} is verifier-fixed"
            );
        }
        let mut reordered_roles = claims;
        reordered_roles.certificate_or_crl[signature]
            .cross_sources
            .swap(0, 1);
        assert_eq!(
            reordered_roles.encode_x5v1_v1(),
            Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
        );
    }
    for role in 0..P256_TERMINAL_WALLET_CROSS_SOURCES_V1 {
        let mut wrong_role = claims;
        wrong_role.wallet.cross_sources[role].role =
            if role == P256_TERMINAL_WALLET_CROSS_SOURCES_V1 - 1 {
                P256CrossTraceTerminalRoleV1::ValueWriter
            } else {
                P256CrossTraceTerminalRoleV1::WalletLowS
            };
        assert_eq!(
            wrong_role.encode_x5v1_v1(),
            Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim),
            "wallet cross role {role} is verifier-fixed"
        );
    }
    let mut reordered_roles = claims;
    reordered_roles.wallet.cross_sources.swap(0, 1);
    assert_eq!(
        reordered_roles.encode_x5v1_v1(),
        Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
    );

    let mut swapped_signatures = claims;
    swapped_signatures.certificate_or_crl.swap(0, 1);
    let swapped_encoding = swapped_signatures
        .encode_x5v1_v1()
        .expect("same-role signatures retain canonical wire positions");
    assert!(
        replay_zk_x509_p256_terminal_claims_v1(claims, &swapped_encoding)
            .expect("swapped signatures parse at fixed positions")
            .iter()
            .any(|residue| *residue != F::ZERO)
    );

    for claim_index in 0..P256_TERMINAL_CLAIM_RECORDS_V1 {
        let mut noncanonical = claims;
        noncanonical
            .set_claim_value_v1(claim_index, F(GOLDILOCKS_MODULUS_V1))
            .expect("bounded P-256 claim address");
        assert_eq!(
            noncanonical.encode_x5v1_v1(),
            Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim),
            "claim {claim_index} is canonical-checked before encoding"
        );
    }

    let mut extremes = claims;
    for claim_index in 0..P256_TERMINAL_CLAIM_RECORDS_V1 {
        extremes
            .set_claim_value_v1(
                claim_index,
                if claim_index % 2 == 0 {
                    F::ZERO
                } else {
                    F(GOLDILOCKS_MODULUS_V1 - 1)
                },
            )
            .expect("bounded P-256 claim address");
    }
    let extremes_encoded = extremes
        .encode_x5v1_v1()
        .expect("canonical P-256 field extremes");
    assert_eq!(
        ZkX509P256TerminalClaimsV1::decode_x5v1_v1(&extremes_encoded),
        Ok(extremes)
    );
    assert_eq!(
        ZkX509P256TerminalClaimsV1::from_p256_air_terminals_v1(
            extremes.certificate_or_crl,
            extremes.wallet,
        ),
        Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim),
        "canonical field encodings cannot bypass native AIR equalities"
    );

    for claim_index in 0..P256_TERMINAL_CLAIM_RECORDS_V1 {
        let raw = claims
            .claim_value_v1(claim_index)
            .expect("bounded P-256 claim")
            .0;
        let mut malformed_committed = claims;
        malformed_committed
            .set_claim_value_v1(claim_index, F(raw + 1))
            .expect("bounded P-256 committed claim");
        assert_eq!(
            evaluate_zk_x509_p256_terminal_claim_residues_v1(malformed_committed, claims,),
            Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim),
            "committed AIR terminal {claim_index} must satisfy its native equality"
        );

        let mut noncanonical_committed = claims;
        noncanonical_committed
            .set_claim_value_v1(claim_index, F(GOLDILOCKS_MODULUS_V1))
            .expect("bounded P-256 committed claim");
        assert_eq!(
            evaluate_zk_x509_p256_terminal_claim_residues_v1(noncanonical_committed, claims,),
            Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim),
            "committed AIR terminal {claim_index} must be canonical"
        );
    }

    for signature in 0..P256_X5S1_SIGNATURES_V1 {
        for pair in 0..4 {
            for lane in 0..P256_CROSS_TRACE_LANES_V1 {
                let mut coordinated = claims;
                let (buses, _, _) = coordinated
                    .signature_parts_mut_v1(signature)
                    .expect("bounded P-256 signature");
                match pair {
                    0 => {
                        buses.value_execution[lane] = buses.value_execution[lane].add(F::ONE);
                        buses.value_sorted[lane] = buses.value_sorted[lane].add(F::ONE);
                    }
                    1 => {
                        buses.value_arithmetic_copy[lane] =
                            buses.value_arithmetic_copy[lane].add(F::ONE);
                        buses.arithmetic_value_copy[lane] =
                            buses.arithmetic_value_copy[lane].add(F::ONE);
                    }
                    2 => {
                        buses.arithmetic_scalar[lane] = buses.arithmetic_scalar[lane].add(F::ONE);
                        buses.scalar_bus_arithmetic[lane] =
                            buses.scalar_bus_arithmetic[lane].add(F::ONE);
                    }
                    3 => {
                        buses.window_scalar[lane] = buses.window_scalar[lane].add(F::ONE);
                        buses.scalar_bus_window[lane] = buses.scalar_bus_window[lane].add(F::ONE);
                    }
                    _ => unreachable!(),
                }
                assert_eq!(
                    ZkX509P256TerminalClaimsV1::from_p256_air_terminals_v1(
                        coordinated.certificate_or_crl,
                        coordinated.wallet,
                    ),
                    Ok(coordinated),
                    "coordinated bus forgery preserves only the internal equality"
                );
                let coordinated_encoding = coordinated
                    .encode_x5v1_v1()
                    .expect("self-consistent coordinated bus claims");
                assert_eq!(
                    replay_zk_x509_p256_terminal_claims_v1(claims, &coordinated_encoding,)
                        .expect("coordinated bus claims parse")
                        .iter()
                        .filter(|residue| **residue != F::ZERO)
                        .count(),
                    2,
                    "signature {signature} bus pair {pair} lane {lane} remains AIR-bound"
                );
            }
        }
    }

    for signature in 0..P256_X5S1_SIGNATURES_V1 {
        let cross_count = if signature < P256_X5S1_CERTIFICATE_OR_CRL_SIGNATURES_V1 {
            P256_TERMINAL_CERTIFICATE_CROSS_SOURCES_V1
        } else {
            P256_TERMINAL_WALLET_CROSS_SOURCES_V1
        };
        for source in 0..cross_count {
            for lane in 0..P256_CROSS_TRACE_LANES_V1 {
                let mut coordinated = claims;
                let (_, cross_sources, sink) = coordinated
                    .signature_parts_mut_v1(signature)
                    .expect("bounded P-256 signature");
                cross_sources[source].terminal[lane] =
                    cross_sources[source].terminal[lane].add(F::ONE);
                if source + 1 < cross_sources.len() {
                    cross_sources[source + 1].start[lane] =
                        cross_sources[source + 1].start[lane].add(F::ONE);
                } else {
                    sink[lane] = sink[lane].add(F::ONE);
                }
                assert_eq!(
                    ZkX509P256TerminalClaimsV1::from_p256_air_terminals_v1(
                        coordinated.certificate_or_crl,
                        coordinated.wallet,
                    ),
                    Ok(coordinated),
                    "coordinated cross-source forgery preserves only the internal equality"
                );
                let coordinated_encoding = coordinated
                    .encode_x5v1_v1()
                    .expect("self-consistent coordinated cross claims");
                assert_eq!(
                    replay_zk_x509_p256_terminal_claims_v1(claims, &coordinated_encoding,)
                        .expect("coordinated cross claims parse")
                        .iter()
                        .filter(|residue| **residue != F::ZERO)
                        .count(),
                    2,
                    "signature {signature} cross source {source} lane {lane} remains AIR-bound"
                );
            }
        }
    }

    let mut wrong_committed_role = claims;
    wrong_committed_role.wallet.cross_sources[0].role = P256CrossTraceTerminalRoleV1::WalletLowS;
    assert_eq!(
        evaluate_zk_x509_p256_terminal_claim_residues_v1(wrong_committed_role, claims),
        Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
    );
    assert_eq!(
        ZkX509P256TerminalClaimsV1::claim_address_v1(P256_TERMINAL_CLAIM_RECORDS_V1),
        None
    );
    assert_eq!(
        ZkX509P256TerminalClaimsV1::signature_role_v1(P256_X5S1_SIGNATURES_V1),
        None
    );
    assert_eq!(claims.signature_parts_v1(P256_X5S1_SIGNATURES_V1), None);
    assert_eq!(claims.claim_value_v1(P256_TERMINAL_CLAIM_RECORDS_V1), None);
    let mut out_of_range = claims;
    assert_eq!(
        out_of_range.set_claim_value_v1(P256_TERMINAL_CLAIM_RECORDS_V1, F::ZERO),
        Err(ZkX509Rfc5280StarkErrorV1::TerminalClaim)
    );
}

#[test]
fn every_auxiliary_column_has_one_canonical_replay_descriptor() {
    for column in 0..ZK_X509_RFC5280_STARK_AUX_WIDTH_V1 {
        let descriptors = [
            product_aux_column_descriptor_v1(column).is_some(),
            output_role_aux_column_descriptor_v1(column).is_some(),
            serial_product_aux_column_descriptor_v1(column).is_some(),
            grammar_ordinal_product_aux_column_descriptor_v1(column).is_some(),
            lookup_aux_column_descriptor_v1(column).is_some(),
            profile_lookup_aux_column_descriptor_v1(column).is_some(),
            grammar_lookup_aux_column_descriptor_v1(column).is_some(),
        ];
        assert_eq!(
            descriptors.into_iter().filter(|matched| *matched).count(),
            1,
            "auxiliary column {column} must have one replay equation"
        );
    }
    for column in [
        ZK_X509_RFC5280_STARK_AUX_WIDTH_V1,
        ZK_X509_RFC5280_STARK_AUX_WIDTH_V1 + 1,
        usize::MAX,
    ] {
        assert!(product_aux_column_descriptor_v1(column).is_none());
        assert!(output_role_aux_column_descriptor_v1(column).is_none());
        assert!(serial_product_aux_column_descriptor_v1(column).is_none());
        assert!(grammar_ordinal_product_aux_column_descriptor_v1(column).is_none());
        assert!(lookup_aux_column_descriptor_v1(column).is_none());
        assert!(profile_lookup_aux_column_descriptor_v1(column).is_none());
        assert!(grammar_lookup_aux_column_descriptor_v1(column).is_none());
    }
}

#[test]
fn canonical_column_provider_replays_base_aux_and_proof_claims() {
    let trace = canonical_trace_v1();
    let material =
        build_zk_x509_rfc5280_stark_base_material_v1(&trace).expect("canonical base material");
    let der_challenges = der_challenges_v1();
    let challenges = challenges_v1();
    let provider =
        ZkX509Rfc5280StarkColumnProviderV1::new_v1(&material, der_challenges, challenges)
            .expect("canonical RFC column provider");

    let base_active = provider
        .build_base_column_v1(BASE_ACTIVE)
        .expect("base active column");
    let fixed_first = provider
        .build_fixed_column_v1(FIX_GLOBAL_FIRST)
        .expect("fixed first column");
    assert_eq!(base_active.len(), ZK_X509_RFC5280_STARK_TRACE_SIZE_V1);
    assert_eq!(fixed_first.len(), ZK_X509_RFC5280_STARK_TRACE_SIZE_V1);
    for row in [
        0,
        material.schedule.starts[ZkX509Rfc5280StarkFamilyV1::SourceNode as usize],
        material.schedule.starts[ZkX509Rfc5280StarkFamilyV1::Grammar as usize],
        material.schedule.starts[ZkX509Rfc5280StarkFamilyV1::Padding as usize],
        ZK_X509_RFC5280_STARK_TRACE_SIZE_V1 - 1,
    ] {
        assert_eq!(
            base_active[row],
            provider.base_row_v1(row).expect("base row")[BASE_ACTIVE]
        );
        assert_eq!(
            fixed_first[row],
            provider.fixed_row_v1(row).expect("fixed row")[FIX_GLOBAL_FIRST]
        );
    }
    assert_eq!(fixed_first[0], F::ONE);
    assert!(fixed_first[1..].iter().all(|value| *value == F::ZERO));
    assert_eq!(
        provider.build_base_column_v1(ZK_X509_RFC5280_STARK_BASE_WIDTH_V1),
        Err(ZkX509Rfc5280StarkErrorV1::Shape)
    );
    assert_eq!(
        provider.build_fixed_column_v1(ZK_X509_RFC5280_STARK_FIXED_WIDTH_V1),
        Err(ZkX509Rfc5280StarkErrorV1::Shape)
    );
    assert_eq!(
        provider.build_aux_column_v1(ZK_X509_RFC5280_STARK_AUX_WIDTH_V1),
        Err(ZkX509Rfc5280StarkErrorV1::Shape)
    );

    let claims = provider.terminal_claims_v1();
    let current = provider.base_row_v1(0).expect("first base row");
    let next = provider.base_row_v1(1).expect("next base row");
    let fixed = provider.fixed_row_v1(0).expect("first fixed row");
    let current_aux = neutral_aux_v1();
    let next_aux = neutral_aux_v1();
    let canonical_residues = evaluate_zk_x509_rfc5280_stark_residues_v1(
        &current,
        &next,
        &current_aux,
        &next_aux,
        &fixed,
        der_challenges,
        challenges,
        claims,
    )
    .expect("canonical opened-row evaluation");
    assert_eq!(canonical_residues[8], F::ZERO);
    assert_eq!(canonical_residues[25], F::ZERO);
    let mut changed_value = current;
    changed_value[BASE_VALUE] = changed_value[BASE_VALUE].add(F::ONE);
    assert_ne!(
        evaluate_zk_x509_rfc5280_stark_residues_v1(
            &changed_value,
            &next,
            &current_aux,
            &next_aux,
            &fixed,
            der_challenges,
            challenges,
            claims,
        )
        .expect("mutated opened-row evaluation")[8],
        F::ZERO,
        "the provider byte value is constrained to its committed bits"
    );
    let mut changed_helper = current;
    changed_helper[BASE_COPY_VALUE] = changed_helper[BASE_COPY_VALUE].add(F::ONE);
    assert_ne!(
        evaluate_zk_x509_rfc5280_stark_residues_v1(
            &changed_helper,
            &next,
            &current_aux,
            &next_aux,
            &fixed,
            der_challenges,
            challenges,
            claims,
        )
        .expect("mutated helper evaluation")[25],
        F::ZERO,
        "the highest provider base column is algebraically replayed"
    );

    let encoded = provider
        .encoded_terminal_claims_v1()
        .expect("proof-carried X5R1 claims");
    assert_eq!(
        ZkX509Rfc5280StarkTerminalClaimsV1::decode_x5r1_v1(&encoded),
        Ok(claims)
    );
    let der_source = zk_x509_rfc5280_der_source_terminals_v1(&trace, der_challenges)
        .expect("independent DER source terminals");
    assert_eq!(claims.relations[0], der_source.input_byte);
    assert_eq!(claims.relations[1], der_source.node);

    let output = zk_x509_rfc5280_output_terminals_v1(&trace, challenges)
        .expect("independent output terminals");
    let mut expected_producer = [F::ONE; ZK_X509_RFC5280_STARK_BUS_LANES_V1];
    let mut expected_consumer = [F::ONE; ZK_X509_RFC5280_STARK_BUS_LANES_V1];
    for role in 0..OUTPUT_ROLE_COUNT_V1 {
        assert_eq!(claims.output_roles[role].role, OUTPUT_ROLES_V1[role]);
        assert_eq!(
            claims.output_roles[role].producer_products,
            output.producer[role]
        );
        assert_eq!(
            claims.output_roles[role].consumer_products,
            output.consumer[role]
        );
        for lane in 0..ZK_X509_RFC5280_STARK_BUS_LANES_V1 {
            expected_producer[lane] = expected_producer[lane].mul(output.producer[role][lane]);
            expected_consumer[lane] = expected_consumer[lane].mul(output.consumer[role][lane]);
        }
    }
    assert_eq!(claims.relations[4], expected_producer);
    assert_eq!(claims.relations[5], expected_consumer);
    assert_eq!(
        claims.governed_trust_anchor_products_v1().consumer_products,
        output.consumer[output_role_index_v1(ZkX509Rfc5280OutputRoleV1::GovernedTrustAnchor)]
    );
    assert_eq!(
        claims.certificate_slot_active_products_v1(),
        claims.output_roles[output_role_index_v1(ZkX509Rfc5280OutputRoleV1::CertificateSlotActive)]
    );
    assert_eq!(
        claims.relations[2..4],
        [[F::ONE; ZK_X509_RFC5280_STARK_BUS_LANES_V1]; 2]
    );

    let root_role_index = output_role_index_v1(ZkX509Rfc5280OutputRoleV1::GovernedTrustAnchor);
    let root_selector = output_role_fixed_selector_column_v1(root_role_index, true);
    let root_row = (0..ZK_X509_RFC5280_STARK_TRACE_SIZE_V1 - 1)
        .find(|row| {
            provider.fixed_row_v1(*row).expect("canonical fixed row")[root_selector] == F::ONE
        })
        .expect("governed root-SPKI consumer row");
    let root_aux_column = output_role_aux_column_v1(root_role_index, true, 0);
    let root_column = provider
        .build_aux_column_v1(root_aux_column)
        .expect("root-SPKI prefix product");
    let root_current = provider
        .base_row_v1(root_row)
        .expect("root-SPKI current base row");
    let root_next = provider
        .base_row_v1(root_row + 1)
        .expect("root-SPKI next base row");
    let root_fixed = provider
        .fixed_row_v1(root_row)
        .expect("root-SPKI fixed row");
    let mut root_current_aux = neutral_aux_v1();
    let mut root_next_aux = neutral_aux_v1();
    root_current_aux[root_aux_column] = root_column[root_row];
    root_next_aux[root_aux_column] = root_column[root_row + 1];
    let role_residue_offset: usize = RFC5280_RESIDUE_SECTIONS_V1[..14]
        .iter()
        .map(|(_, count)| count)
        .sum::<usize>()
        + (root_role_index * OUTPUT_ENDPOINT_COUNT_V1 + output_endpoint_index_v1(true))
            * ZK_X509_RFC5280_STARK_BUS_LANES_V1
            * 2;
    let root_residues = evaluate_zk_x509_rfc5280_stark_residues_v1(
        &root_current,
        &root_next,
        &root_current_aux,
        &root_next_aux,
        &root_fixed,
        der_challenges,
        challenges,
        claims,
    )
    .expect("canonical per-role root-SPKI recurrence");
    assert_eq!(root_residues[role_residue_offset], F::ZERO);

    let mut wrong_root_next_aux = root_next_aux;
    wrong_root_next_aux[root_aux_column] = wrong_root_next_aux[root_aux_column].add(F::ONE);
    assert_ne!(
        evaluate_zk_x509_rfc5280_stark_residues_v1(
            &root_current,
            &root_next,
            &root_current_aux,
            &wrong_root_next_aux,
            &root_fixed,
            der_challenges,
            challenges,
            claims,
        )
        .expect("mutated per-role root-SPKI recurrence")[role_residue_offset],
        F::ZERO,
        "the governed root-SPKI product cannot skip or alter its selected factor"
    );

    let mut wrong_root_fixed = root_fixed;
    wrong_root_fixed[root_selector] = F::ZERO;
    assert_ne!(
        evaluate_zk_x509_rfc5280_stark_residues_v1(
            &root_current,
            &root_next,
            &root_current_aux,
            &root_next_aux,
            &wrong_root_fixed,
            der_challenges,
            challenges,
            claims,
        )
        .expect("mutated verifier-fixed root selector")[role_residue_offset],
        F::ZERO,
        "the role product is gated only by the authenticated verifier selector"
    );

    let mut final_aux = [F::ZERO; ZK_X509_RFC5280_STARK_AUX_WIDTH_V1];
    for (_, relation, after) in RFC5280_TERMINAL_CLAIM_RELATIONS_V1 {
        for lane in 0..ZK_X509_RFC5280_STARK_BUS_LANES_V1 {
            let column = provider
                .build_aux_column_v1(after + lane)
                .expect("terminal auxiliary column");
            assert_eq!(column.len(), ZK_X509_RFC5280_STARK_TRACE_SIZE_V1);
            final_aux[after + lane] = *column.last().expect("nonempty native column");
            assert_eq!(final_aux[after + lane], claims.relations[relation][lane]);
        }
    }
    for role_index in 0..OUTPUT_ROLE_COUNT_V1 {
        for consumer in [false, true] {
            let expected = if consumer {
                claims.output_roles[role_index].consumer_products
            } else {
                claims.output_roles[role_index].producer_products
            };
            for (lane, expected) in expected.into_iter().enumerate() {
                let auxiliary_column = output_role_aux_column_v1(role_index, consumer, lane);
                let column = provider
                    .build_aux_column_v1(auxiliary_column)
                    .expect("output-role terminal auxiliary column");
                final_aux[auxiliary_column] = *column.last().expect("nonempty native column");
                assert_eq!(final_aux[auxiliary_column], expected);
            }
        }
    }
    assert!(
        replay_zk_x509_rfc5280_terminal_claims_v1(F::ONE, &final_aux, &encoded)
            .expect("verifier replay")
            .iter()
            .all(|residue| *residue == F::ZERO)
    );
}

#[test]
fn private_geometry_mutations_do_not_change_public_schedule_digest() {
    let public = ZkX509Rfc5280StarkShapeV1::default();
    let digest = public.schedule_digest().expect("digest");
    let shape = maximum_private_shape_v1();
    let mut mutations = Vec::new();
    let mut changed = shape.clone();
    changed.crl_entries -= 1;
    refresh_private_shape_derived_rows_v1(&mut changed);
    mutations.push(changed);
    changed = shape.clone();
    changed.disclosed_attributes -= 1;
    refresh_private_shape_derived_rows_v1(&mut changed);
    mutations.push(changed);
    changed = shape.clone();
    changed.top_node_counts[0] -= 1;
    refresh_private_shape_derived_rows_v1(&mut changed);
    mutations.push(changed);
    changed = shape.clone();
    changed.io_channels += 1;
    refresh_private_shape_derived_rows_v1(&mut changed);
    mutations.push(changed);
    for mutation in mutations {
        mutation.validate().expect("valid private mutation");
        assert_eq!(
            ZkX509Rfc5280StarkShapeV1::default()
                .schedule_digest()
                .expect("constant public digest"),
            digest,
            "private counts and lengths never enter the public transcript"
        );
    }
}

#[test]
fn output_grand_product_is_total_at_a_forced_zero_factor() {
    let endpoint = ZkX509IoEndpointV1 {
        role: ZkX509IoSegmentRoleV1::StrictDer,
        instance: 0,
    };
    let mut challenges = challenges_v1();
    let values = [
        F(80),
        F(ZkX509Rfc5280OutputRoleV1::Projection as u64),
        F(7),
        F(endpoint_role_code_v1(endpoint.role).expect("endpoint role")),
        F(u64::from(endpoint.instance)),
        F(2),
        F(3),
        F::ONE,
        F::ZERO,
        F::ZERO,
        F::ZERO,
        F::ZERO,
    ];
    let non_domain_sum = values[1..]
        .iter()
        .zip(&challenges.tuple[0][1..])
        .fold(F::ZERO, |sum, (value, coefficient)| {
            sum.add(value.mul(*coefficient))
        });
    challenges.tuple[0][0] =
        F::ZERO.sub(non_domain_sum.mul(F(80).inv().expect("nonzero output domain separator")));
    challenges.validate().expect("forced-zero challenges");
    assert_eq!(
        output_factor_v1(
            ZkX509Rfc5280OutputRoleV1::Projection,
            7,
            endpoint,
            2,
            3,
            true,
            0,
            challenges,
        )
        .expect("zero product factor is not a completeness error"),
        F::ZERO
    );
}

#[test]
fn private_depth_selector_and_optional_slot_dummy_are_canonical() {
    let mut depth_two = maximum_private_shape_v1();
    depth_two.chain_depth = 2;
    depth_two.certificate_slot_2_active = F::ZERO;
    depth_two.top_document_count = 3;
    depth_two.top_document_lengths[3] = 0;
    depth_two.top_node_counts[3] = 0;
    // Embedded documents are byte ranges copied from the active
    // top-level documents. Removing the fourth 4 KiB document therefore
    // also requires a physically possible embedded-byte geometry instead
    // of retaining the depth-three 16 KiB maximum.
    depth_two.embedded_document_count = 11;
    depth_two.embedded_document_lengths[11..].fill(0);
    depth_two.embedded_node_counts[11..].fill(0);
    depth_two.embedded_copy_rows = depth_two.embedded_document_lengths[..11]
        .iter()
        .map(|length| u32::from(*length))
        .sum();
    refresh_private_shape_derived_rows_v1(&mut depth_two);
    depth_two.validate().expect("canonical depth-two geometry");

    let mut flipped = depth_two.clone();
    flipped.certificate_slot_2_active = F::ONE;
    assert_eq!(
        flipped.validate(),
        Err(ZkX509Rfc5280StarkErrorV1::Shape),
        "the private selector is exactly depth == 3"
    );
    let mut noncanonical_dummy_bytes = depth_two.clone();
    noncanonical_dummy_bytes.top_document_lengths[3] = 1;
    assert_eq!(
        noncanonical_dummy_bytes.validate(),
        Err(ZkX509Rfc5280StarkErrorV1::Shape)
    );
    let mut noncanonical_dummy_nodes = depth_two.clone();
    noncanonical_dummy_nodes.top_node_counts[3] = 1;
    assert_eq!(
        noncanonical_dummy_nodes.validate(),
        Err(ZkX509Rfc5280StarkErrorV1::Shape)
    );
    let mut noncanonical_calendar_phase_count = depth_two.clone();
    noncanonical_calendar_phase_count.calendar_rows += 1;
    assert_eq!(
        noncanonical_calendar_phase_count.validate(),
        Err(ZkX509Rfc5280StarkErrorV1::Shape),
        "calendar rows are exactly six physical phases per semantic timestamp"
    );

    let schedule =
        compile_zk_x509_rfc5280_stark_fixed_schedule_v1(ZkX509Rfc5280StarkShapeV1::default())
            .expect("fixed schedule");
    let cert2_first = schedule.starts[ZkX509Rfc5280StarkFamilyV1::SourceByte as usize]
        + 3 * ZK_X509_RFC5280_MAX_TOP_LEVEL_DOCUMENT_BYTES_V1;
    let fixed = schedule
        .fixed_row(cert2_first)
        .expect("optional-slot fixed row");

    let depth_two_row = [F::ZERO; ZK_X509_RFC5280_STARK_BASE_WIDTH_V1];
    assert!(
        private_geometry_residues_v1(&depth_two_row, &depth_two_row, &fixed)
            .iter()
            .all(|residue| *residue == F::ZERO),
        "depth two uses the unique inactive all-zero slot"
    );
    let mut depth_two_active = depth_two_row;
    depth_two_active[BASE_ACTIVE] = F::ONE;
    assert!(
        private_geometry_residues_v1(&depth_two_active, &depth_two_active, &fixed)
            .iter()
            .any(|residue| *residue != F::ZERO),
        "depth two cannot activate certificate slot two"
    );
    let mut nonzero_dummy = depth_two_row;
    nonzero_dummy[BASE_VALUE] = F::ONE;
    assert!(
        private_geometry_residues_v1(&nonzero_dummy, &depth_two_row, &fixed)
            .iter()
            .any(|residue| *residue != F::ZERO),
        "inactive dummy byte rows are all-zero outside carried selectors"
    );

    let mut depth_three_row = depth_two_row;
    depth_three_row[BASE_ACTIVE] = F::ONE;
    depth_three_row[BASE_CERT2_ACTIVE] = F::ONE;
    assert!(
        private_geometry_residues_v1(&depth_three_row, &depth_three_row, &fixed)
            .iter()
            .all(|residue| *residue == F::ZERO),
        "depth three activates the optional slot"
    );
    let mut depth_three_inactive = depth_two_row;
    depth_three_inactive[BASE_CERT2_ACTIVE] = F::ONE;
    assert!(
        private_geometry_residues_v1(&depth_three_inactive, &depth_three_inactive, &fixed)
            .iter()
            .any(|residue| *residue != F::ZERO),
        "depth three cannot suppress certificate slot two"
    );
}

#[test]
fn four_lanes_are_distinct_and_global_copy_bound_is_at_least_171_bits() {
    let challenges = challenges_v1();
    challenges.validate().expect("four independent lanes");
    let mut duplicate = challenges;
    duplicate.tuple[3][11] = duplicate.tuple[0][0];
    assert_eq!(
        duplicate.validate(),
        Err(ZkX509Rfc5280StarkErrorV1::Challenge)
    );
    assert_eq!(ZK_X509_RFC5280_STARK_BUS_LANES_V1, 4);
    assert_eq!(ZK_X509_RFC5280_STARK_RELATION_EVENT_BOUND_V1, 1 << 19);
    assert_eq!(ZK_X509_RFC5280_STARK_COMPRESSED_RELATIONS_V1, 29);
    assert_eq!(ZK_X509_RFC5280_STARK_COPY_SOUNDNESS_BITS_V1, 171);
}

#[test]
fn evaluator_inventory_is_exact_and_padding_mutation_is_detected() {
    let current = [F::ZERO; ZK_X509_RFC5280_STARK_BASE_WIDTH_V1];
    let next = current;
    let current_aux = neutral_aux_v1();
    let next_aux = current_aux;
    let mut fixed = [F::ZERO; ZK_X509_RFC5280_STARK_FIXED_WIDTH_V1];
    fixed[ZkX509Rfc5280StarkFamilyV1::Padding as usize] = F::ONE;
    let claims = terminal_claims_v1();
    let residues = evaluate_zk_x509_rfc5280_stark_residues_v1(
        &current,
        &next,
        &current_aux,
        &next_aux,
        &fixed,
        der_challenges_v1(),
        challenges_v1(),
        claims,
    )
    .expect("total evaluator");
    assert_eq!(residues.len(), ZK_X509_RFC5280_STARK_CONSTRAINT_COUNT_V1);
    assert!(residues.iter().all(|residue| *residue == F::ZERO));

    let mut changed = current;
    changed[BASE_A] = F::ONE;
    let residues = evaluate_zk_x509_rfc5280_stark_residues_v1(
        &changed,
        &next,
        &current_aux,
        &next_aux,
        &fixed,
        der_challenges_v1(),
        challenges_v1(),
        claims,
    )
    .expect("mutated evaluator");
    assert!(residues.iter().any(|residue| *residue != F::ZERO));

    let mut changed_high_column = current;
    changed_high_column[SERIAL_SLACK_BITS + 7] = F::ONE;
    let residues = evaluate_zk_x509_rfc5280_stark_residues_v1(
        &changed_high_column,
        &next,
        &current_aux,
        &next_aux,
        &fixed,
        der_challenges_v1(),
        challenges_v1(),
        claims,
    )
    .expect("high-column padding mutation evaluator");
    assert!(
        residues.iter().any(|residue| *residue != F::ZERO),
        "inactive serial bit columns must be zero on padding rows"
    );
    assert!(ZK_X509_RFC5280_STARK_CONSTRAINT_COUNT_V1 <= usize::from(u16::MAX));
}

fn affine_value_v1(seed: u64, domain: u64, column: usize, point: u64) -> F {
    let column = u64::try_from(column).expect("test column fits u64");
    let intercept = F(seed
        .checked_mul(1_009)
        .and_then(|value| value.checked_add(domain * 131))
        .and_then(|value| value.checked_add(column * 17))
        .and_then(|value| value.checked_add(1))
        .expect("small affine intercept"));
    let slope = F(seed
        .checked_mul(313)
        .and_then(|value| value.checked_add(domain * 29))
        .and_then(|value| value.checked_add(column * 43))
        .and_then(|value| value.checked_add(7))
        .expect("small nonzero affine slope"));
    intercept.add(slope.mul(F(point)))
}

fn finite_difference_degree_v1(mut samples: Vec<F>) -> usize {
    let mut maximum_nonzero_order = 0;
    for order in 0..samples.len() {
        if samples.iter().any(|value| *value != F::ZERO) {
            maximum_nonzero_order = order;
        }
        if samples.len() == 1 {
            break;
        }
        samples = samples
            .windows(2)
            .map(|window| window[1].sub(window[0]))
            .collect();
    }
    maximum_nonzero_order
}

#[test]
fn full_opened_input_affine_degree_inventory_is_exactly_four() {
    const SAMPLE_POINTS: u64 = 9;
    let mut maximum_degrees = vec![0_usize; ZK_X509_RFC5280_STARK_CONSTRAINT_COUNT_V1];
    for seed in [3_u64, 5, 11] {
        let mut samples = vec![
            Vec::with_capacity(SAMPLE_POINTS as usize);
            ZK_X509_RFC5280_STARK_CONSTRAINT_COUNT_V1
        ];
        for point in 0..SAMPLE_POINTS {
            let current = core::array::from_fn(|column| affine_value_v1(seed, 1, column, point));
            let next = core::array::from_fn(|column| affine_value_v1(seed, 2, column, point));
            let current_aux =
                core::array::from_fn(|column| affine_value_v1(seed, 3, column, point));
            let next_aux = core::array::from_fn(|column| affine_value_v1(seed, 4, column, point));
            let fixed = core::array::from_fn(|column| affine_value_v1(seed, 5, column, point));
            let residues = evaluate_zk_x509_rfc5280_stark_residues_v1(
                &current,
                &next,
                &current_aux,
                &next_aux,
                &fixed,
                der_challenges_v1(),
                challenges_v1(),
                terminal_claims_v1(),
            )
            .expect("affine degree evaluator is total");
            for (residue_samples, residue) in samples.iter_mut().zip(residues) {
                residue_samples.push(residue);
            }
        }
        for (maximum, residue_samples) in maximum_degrees.iter_mut().zip(samples) {
            *maximum = (*maximum).max(finite_difference_degree_v1(residue_samples));
        }
    }

    let offenders = maximum_degrees
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, degree)| *degree > usize::from(ZK_X509_RFC5280_STARK_CONSTRAINT_DEGREE_V1))
        .collect::<Vec<_>>();
    assert!(offenders.is_empty(), "degree-four offenders: {offenders:?}");
    assert!(
        maximum_degrees
            .iter()
            .any(|degree| *degree == usize::from(ZK_X509_RFC5280_STARK_CONSTRAINT_DEGREE_V1)),
        "the registered degree must be attained, not only upper-bounded"
    );
    let inventory = core::array::from_fn::<_, 5, _>(|degree| {
        maximum_degrees
            .iter()
            .filter(|actual| **actual == degree)
            .count()
    });
    const EXPECTED_AFFINE_DEGREE_INVENTORY_V1: [usize; 5] = [0, 1, 617, 217, 392];
    assert_eq!(
        inventory, EXPECTED_AFFINE_DEGREE_INVENTORY_V1,
        "the full-input interpolation is a proof-shape pin, independent of evaluator sections"
    );
    assert_eq!(inventory.iter().sum::<usize>(), maximum_degrees.len());
}

#[test]
fn every_committed_degree_normalization_helper_is_constrained() {
    let current = [F::ZERO; ZK_X509_RFC5280_STARK_BASE_WIDTH_V1];
    let next = current;
    let current_aux = neutral_aux_v1();
    let next_aux = current_aux;
    let mut fixed = [F::ZERO; ZK_X509_RFC5280_STARK_FIXED_WIDTH_V1];
    fixed[ZkX509Rfc5280StarkFamilyV1::Padding as usize] = F::ONE;
    let direct_helpers = [
        BASE_GRAMMAR_ORDINAL,
        BASE_EXPECTED_ROOT_KIND,
        BASE_PROFILE_TABLE_ACTIVE,
        BASE_PROFILE_TABLE_MULTIPLICITY,
        BASE_PROFILE_TOPOLOGY_QUERY_ACTIVE,
        BASE_SERIAL_BYTE_QUERY_ACTIVE,
        BASE_SERIAL_BYTE_QUERY_VALUE,
        BASE_COPY_SOURCE_ACTIVE,
        BASE_COPY_CONSUMER_ACTIVE,
        BASE_COPY_DOMAIN,
        BASE_COPY_KEY_1,
        BASE_COPY_KEY_2,
        BASE_COPY_VALUE,
    ];
    // Thirteen elementary constraints precede this exact helper block:
    // eight byte-bit booleans, byte packing, and four global booleans.
    const HELPER_RESIDUE_START: usize = 13;
    for (helper_index, column) in direct_helpers.into_iter().enumerate() {
        let mut mutated = current;
        mutated[column] = F::ONE;
        let residues = evaluate_zk_x509_rfc5280_stark_residues_v1(
            &mutated,
            &next,
            &current_aux,
            &next_aux,
            &fixed,
            der_challenges_v1(),
            challenges_v1(),
            terminal_claims_v1(),
        )
        .expect("helper mutation evaluator");
        assert_ne!(
            residues[HELPER_RESIDUE_START + helper_index],
            F::ZERO,
            "helper column {column} must have its own defining constraint"
        );
    }
    for column in [BASE_ORDINAL_NEXT_ACTIVE, BASE_ORDINAL_EQUAL_CONTINUE] {
        let mut mutated = current;
        mutated[column] = F::ONE;
        let residues = evaluate_zk_x509_rfc5280_stark_residues_v1(
            &mutated,
            &next,
            &current_aux,
            &next_aux,
            &fixed,
            der_challenges_v1(),
            challenges_v1(),
            terminal_claims_v1(),
        )
        .expect("ordinal helper mutation evaluator");
        assert!(
            residues.iter().any(|residue| *residue != F::ZERO),
            "ordinal helper column {column} must be constrained"
        );
    }
}

#[test]
fn physical_copy_phase_mutations_are_rejected() {
    let schedule =
        compile_zk_x509_rfc5280_stark_fixed_schedule_v1(ZkX509Rfc5280StarkShapeV1::default())
            .expect("fixed schedule");

    let comparison = canonical_serial_comparisons_v1(&[7], &[vec![8]])
        .expect("canonical comparison")
        .remove(0);
    let serial_row =
        build_zk_x509_rfc5280_serial_comparison_rows_v1(&comparison).expect("serial rows")[0];
    let serial_start = schedule.starts[ZkX509Rfc5280StarkFamilyV1::SerialCompare as usize];
    let serial_fixed = schedule
        .fixed_row(serial_start)
        .expect("serial left-copy phase");
    let serial_current = normalized_row_v1(serial_row, &serial_fixed);
    let (current_aux, next_aux) = serial_comparator_aux_v1(&serial_current);
    let canonical = evaluate_zk_x509_rfc5280_stark_residues_v1(
        &serial_current,
        &serial_row,
        &current_aux,
        &next_aux,
        &serial_fixed,
        der_challenges_v1(),
        challenges_v1(),
        terminal_claims_v1(),
    )
    .expect("serial left phase evaluator");
    assert!(canonical.iter().all(|residue| *residue == F::ZERO));
    let mut changed_serial_right_phase = serial_row;
    changed_serial_right_phase[BASE_A] = changed_serial_right_phase[BASE_A].add(F::ONE);
    let rejected = evaluate_zk_x509_rfc5280_stark_residues_v1(
        &serial_current,
        &changed_serial_right_phase,
        &current_aux,
        &next_aux,
        &serial_fixed,
        der_challenges_v1(),
        challenges_v1(),
        terminal_claims_v1(),
    )
    .expect("serial phase mutation evaluator");
    assert!(
        rejected.iter().any(|residue| *residue != F::ZERO),
        "left and right physical serial phases cannot carry different copy tuples"
    );

    let calendar_start = schedule.starts[ZkX509Rfc5280StarkFamilyV1::Calendar as usize];
    let calendar_fixed = schedule
        .fixed_row(calendar_start)
        .expect("calendar component-zero phase");
    let calendar_row = active_zero_row_v1();
    let calendar_current = normalized_row_v1(calendar_row, &calendar_fixed);
    let (current_aux, next_aux) = serial_comparator_aux_v1(&calendar_current);
    let canonical = evaluate_zk_x509_rfc5280_stark_residues_v1(
        &calendar_current,
        &calendar_row,
        &current_aux,
        &next_aux,
        &calendar_fixed,
        der_challenges_v1(),
        challenges_v1(),
        terminal_claims_v1(),
    )
    .expect("calendar phase evaluator");
    assert!(canonical.iter().all(|residue| *residue == F::ZERO));
    let mut changed_calendar_phase = calendar_row;
    changed_calendar_phase[BASE_C] = F::ONE;
    let rejected = evaluate_zk_x509_rfc5280_stark_residues_v1(
        &calendar_current,
        &changed_calendar_phase,
        &current_aux,
        &next_aux,
        &calendar_fixed,
        der_challenges_v1(),
        challenges_v1(),
        terminal_claims_v1(),
    )
    .expect("calendar phase mutation evaluator");
    assert!(
        rejected.iter().any(|residue| *residue != F::ZERO),
        "six physical calendar phases must copy one common semantic row"
    );
}

#[test]
fn normalized_copy_product_is_total_at_a_forced_zero_factor() {
    let schedule =
        compile_zk_x509_rfc5280_stark_fixed_schedule_v1(ZkX509Rfc5280StarkShapeV1::default())
            .expect("fixed schedule");
    let comparison = canonical_serial_comparisons_v1(&[7], &[vec![8]])
        .expect("canonical comparison")
        .remove(0);
    let row = build_zk_x509_rfc5280_serial_comparison_rows_v1(&comparison).expect("serial rows")[0];
    let serial_start = schedule.starts[ZkX509Rfc5280StarkFamilyV1::SerialCompare as usize];
    let fixed = schedule
        .fixed_row(serial_start)
        .expect("serial left-copy phase");
    let current = normalized_row_v1(row, &fixed);
    let mut challenges = challenges_v1();
    let tuple = [
        current[BASE_COPY_DOMAIN],
        current[BASE_COPY_KEY_1],
        current[BASE_COPY_KEY_2],
        current[BASE_COPY_VALUE],
    ];
    let non_domain_sum = tuple[1..]
        .iter()
        .zip(&challenges.tuple[0][1..4])
        .fold(F::ZERO, |sum, (value, coefficient)| {
            sum.add(value.mul(*coefficient))
        });
    challenges.tuple[0][0] =
        F::ZERO.sub(non_domain_sum.mul(tuple[0].inv().expect("copy domain separator is nonzero")));
    challenges.validate().expect("forced-zero copy challenges");
    assert_eq!(normalized_copy_factor_v1(&current, 0, challenges), F::ZERO);

    let mut current_aux = neutral_aux_v1();
    let mut next_aux = neutral_aux_v1();
    for lane in 0..ZK_X509_RFC5280_STARK_BUS_LANES_V1 {
        let factor = normalized_copy_factor_v1(&current, lane, challenges);
        let after = F::ONE.add(current[BASE_COPY_CONSUMER_ACTIVE].mul(factor.sub(F::ONE)));
        current_aux[AUX_SERIAL_CONSUMER_AFTER + lane] = after;
        next_aux[AUX_SERIAL_CONSUMER_BEFORE + lane] = after;
    }
    assert_eq!(current_aux[AUX_SERIAL_CONSUMER_AFTER], F::ZERO);
    let residues = evaluate_zk_x509_rfc5280_stark_residues_v1(
        &current,
        &row,
        &current_aux,
        &next_aux,
        &fixed,
        der_challenges_v1(),
        challenges,
        terminal_claims_v1(),
    )
    .expect("zero copy factor never invokes an inverse");
    assert!(residues.iter().all(|residue| *residue == F::ZERO));
}

#[test]
fn semantic_source_table_is_unique_and_multiplicity_exact() {
    let cell_a = ZkX509Rfc5280SourceCellV1 {
        document: 0,
        address: 7,
        value: 11,
    };
    let cell_b = ZkX509Rfc5280SourceCellV1 {
        document: 1,
        address: 3,
        value: 13,
    };
    let source_node = ZkX509Rfc5280NodeProvenanceV1 {
        document: 0,
        node: 0,
        parent_node: u16::MAX,
        child_ordinal: 0,
        start: 7,
        content_start: 7,
        content_end: 8,
        depth: 0,
        tag_class: 0,
        constructed: false,
        tag_number: 4,
        role: ZkX509Rfc5280GrammarRoleV1::CertificateOuterAlgorithm,
        role_instance: 0,
    };
    let witness = ZkX509Rfc5280SemanticWitnessV1 {
        fixed_bytes: vec![
            ZkX509Rfc5280FixedByteV1 {
                source: cell_a,
                source_node,
                expected: 11,
                purpose: 1,
                instance: 0,
                variant: 0,
                offset: 0,
                length: 1,
            },
            ZkX509Rfc5280FixedByteV1 {
                source: cell_a,
                source_node,
                expected: 11,
                purpose: 2,
                instance: 0,
                variant: 0,
                offset: 0,
                length: 1,
            },
        ],
        equal_bytes: vec![ZkX509Rfc5280EqualByteV1 {
            left: cell_a,
            right: cell_b,
            purpose: 3,
            instance: 0,
            offset: 0,
        }],
        decimal_cells: vec![cell_b],
        calendar_values: Vec::new(),
        numeric_relations: Vec::new(),
        bit_flags: Vec::new(),
        serial_sources: Vec::new(),
        serial_comparisons: Vec::new(),
    };
    let table = zk_x509_rfc5280_semantic_source_multiplicities_v1(&witness).expect("source table");
    assert_eq!(
        table,
        vec![
            ZkX509Rfc5280SourceMultiplicityV1 {
                source: cell_a,
                required_multiplicity: 3,
            },
            ZkX509Rfc5280SourceMultiplicityV1 {
                source: cell_b,
                required_multiplicity: 2,
            },
        ]
    );
    let mut duplicated = table;
    duplicated.push(duplicated[0]);
    duplicated.sort_unstable_by_key(|entry| entry.source);
    assert!(
        duplicated
            .windows(2)
            .any(|pair| pair[0].source == pair[1].source),
        "a duplicated unique source address is mechanically detectable"
    );
}

#[test]
fn serial_comparison_rows_cover_leaf_and_exact_active_adjacencies() {
    let entries = ZK_X509_MAX_CRL_ENTRIES_V1;
    let comparisons = entries + entries - 1;
    assert_eq!(comparisons, MAX_SERIAL_COMPARISONS_V1);
    assert_eq!(
        comparisons * SERIAL_COMPARISON_WIDTH_V1,
        MAX_SERIAL_COMPARISON_ROWS_V1
    );
    assert_eq!(MAX_SERIAL_COMPARISON_ROWS_V1, 2_667);
    assert_eq!(serial_comparison_count_v1(0), 0);
    assert_eq!(serial_comparison_rows_v1(0), 0);

    let mut empty = maximum_private_shape_v1();
    empty.crl_entries = 0;
    refresh_private_shape_derived_rows_v1(&mut empty);
    empty.validate().expect("empty private CRL census");
    let schedule =
        compile_zk_x509_rfc5280_stark_fixed_schedule_v1(ZkX509Rfc5280StarkShapeV1::default())
            .expect("fixed public schedule");
    assert_eq!(
        schedule.counts[ZkX509Rfc5280StarkFamilyV1::SerialCompare as usize],
        MAX_SERIAL_COMPARISON_PHYSICAL_ROWS_V1,
        "the public comparator capacity is independent of the private CRL census"
    );
    empty.serial_rows = u32::try_from(SERIAL_COMPARISON_WIDTH_V1).expect("fits");
    assert_eq!(empty.validate(), Err(ZkX509Rfc5280StarkErrorV1::Shape));
}

#[test]
fn der_backed_serial_source_proves_sign_octet_content_and_zero_padding() {
    let source = serial_source_fixture_v1(0, &[0xff]);
    let rows = build_zk_x509_rfc5280_serial_source_rows_v1(&source).expect("serial source rows");
    assert_eq!(rows.len(), SERIAL_COMPARISON_WIDTH_V1);
    assert_eq!(rows[0][BASE_IS_WRITE], F::ONE);
    assert_eq!(rows[0][BASE_ADDRESS], F(100));
    assert_eq!(rows[0][SERIAL_SOURCE_QUERY_VALUE], F::ZERO);
    assert_eq!(rows[1][BASE_ADDRESS], F(101));
    assert_eq!(rows[1][SERIAL_SOURCE_QUERY_VALUE], F(0xff));
    assert!(
        rows[2..].iter().all(|row| {
            row[BASE_EQUAL] == F::ZERO
                && row[BASE_VALUE] == F::ZERO
                && row[BASE_IS_WRITE] == F::ZERO
        }),
        "inactive magnitude slots are algebraically canonical padding"
    );
    let (byte_multiplicities, node_multiplicities) =
        zk_x509_rfc5280_serial_lookup_multiplicities_v1(core::slice::from_ref(&source))
            .expect("lookup multiplicities");
    assert_eq!(
        byte_multiplicities
            .iter()
            .map(|entry| (
                entry.source.address,
                entry.source.value,
                entry.required_multiplicity
            ))
            .collect::<Vec<_>>(),
        vec![(100, 0, 1), (101, 0xff, 1)]
    );
    assert_eq!(
        node_multiplicities,
        vec![ZkX509Rfc5280SerialNodeMultiplicityV1 {
            document: 0,
            node: 7,
            required_multiplicity: 21,
        }]
    );

    let schedule =
        compile_zk_x509_rfc5280_stark_fixed_schedule_v1(ZkX509Rfc5280StarkShapeV1::default())
            .expect("source schedule");
    let start = schedule.starts[ZkX509Rfc5280StarkFamilyV1::SerialSource as usize];
    for (offset, source_row) in rows.iter().enumerate() {
        let next = rows.get(offset + 1).unwrap_or(source_row);
        let fixed = schedule
            .fixed_row(start + offset)
            .expect("source fixed row");
        let current = normalized_row_v1(*source_row, &fixed);
        let (current_aux, next_aux) = serial_source_aux_v1(&current, challenges_v1());
        let residues = evaluate_zk_x509_rfc5280_stark_residues_v1(
            &current,
            next,
            &current_aux,
            &next_aux,
            &fixed,
            der_challenges_v1(),
            challenges_v1(),
            terminal_claims_v1(),
        )
        .expect("source evaluator");
        assert!(
            residues.iter().all(|residue| *residue == F::ZERO),
            "DER-backed source offset {offset} must satisfy every local residue"
        );
    }
}

#[test]
fn der_backed_serial_lookup_is_complete_at_a_forced_zero_factor() {
    let source = serial_source_fixture_v1(0, &[0xff]);
    let rows = build_zk_x509_rfc5280_serial_source_rows_v1(&source).expect("serial source rows");
    let current = rows[1];
    let next = rows[2];
    let mut challenges = challenges_v1();
    let non_domain_sum = current[BASE_DOCUMENT]
        .mul(challenges.tuple[0][1])
        .add(current[BASE_ADDRESS].mul(challenges.tuple[0][2]))
        .add(current[SERIAL_SOURCE_QUERY_VALUE].mul(challenges.tuple[0][3]));
    challenges.tuple[0][0] =
        F::ZERO.sub(non_domain_sum.mul(F(91).inv().expect("nonzero serial-byte domain separator")));
    challenges.validate().expect("forced-collision challenges");
    assert_eq!(
        serial_byte_lookup_factor_v1(
            current[BASE_DOCUMENT],
            current[BASE_ADDRESS],
            current[SERIAL_SOURCE_QUERY_VALUE],
            0,
            challenges,
        ),
        F::ZERO
    );

    let schedule =
        compile_zk_x509_rfc5280_stark_fixed_schedule_v1(ZkX509Rfc5280StarkShapeV1::default())
            .expect("source schedule");
    let index = schedule.starts[ZkX509Rfc5280StarkFamilyV1::SerialSource as usize] + 1;
    let fixed = schedule.fixed_row(index).expect("source fixed row");
    let current = normalized_row_v1(current, &fixed);
    let (current_aux, next_aux) = serial_source_aux_v1(&current, challenges);
    let residues = evaluate_zk_x509_rfc5280_stark_residues_v1(
        &current,
        &next,
        &current_aux,
        &next_aux,
        &fixed,
        der_challenges_v1(),
        challenges,
        terminal_claims_v1(),
    )
    .expect("zero-safe source evaluator");
    assert!(residues.iter().all(|residue| *residue == F::ZERO));

    let mut corrupted_aux = current_aux;
    corrupted_aux[AUX_SERIAL_BYTE_QUERY_ZERO] = F::ZERO;
    let residues = evaluate_zk_x509_rfc5280_stark_residues_v1(
        &current,
        &next,
        &corrupted_aux,
        &next_aux,
        &fixed,
        der_challenges_v1(),
        challenges,
        terminal_claims_v1(),
    )
    .expect("corrupted zero-safe source evaluator");
    assert!(residues.iter().any(|residue| *residue != F::ZERO));
}

fn serial_copy_products_v1(
    sources: &[ZkX509Rfc5280SerialSourceV1],
    comparisons: &[ZkX509Rfc5280SerialComparisonV1],
) -> (
    [F; ZK_X509_RFC5280_STARK_BUS_LANES_V1],
    [F; ZK_X509_RFC5280_STARK_BUS_LANES_V1],
) {
    let challenges = challenges_v1();
    let mut producer = [F::ONE; ZK_X509_RFC5280_STARK_BUS_LANES_V1];
    let mut consumer = producer;
    for source in sources {
        for (offset, value) in source.frame.iter().copied().enumerate() {
            for lane in 0..ZK_X509_RFC5280_STARK_BUS_LANES_V1 {
                producer[lane] = producer[lane].mul(serial_copy_factor_v1(
                    F(u64::from(source.logical_id)),
                    F(u64::try_from(offset).expect("offset fits")),
                    F(u64::from(value)),
                    lane,
                    challenges,
                ));
            }
        }
    }
    for comparison in comparisons {
        for (logical_id, frame) in [
            (comparison.left_instance, &comparison.left),
            (comparison.right_instance, &comparison.right),
        ] {
            for (offset, value) in frame.iter().copied().enumerate() {
                for lane in 0..ZK_X509_RFC5280_STARK_BUS_LANES_V1 {
                    consumer[lane] = consumer[lane].mul(serial_copy_factor_v1(
                        F(u64::from(logical_id)),
                        F(u64::try_from(offset).expect("offset fits")),
                        F(u64::from(value)),
                        lane,
                        challenges,
                    ));
                }
            }
        }
    }
    (producer, consumer)
}

#[test]
fn locally_valid_comparator_shadow_values_fail_serial_copy_and_der_lookup() {
    let canonical =
        canonical_serial_comparisons_v1(&[7], &[vec![8]]).expect("canonical comparison");
    let canonical_sources = vec![
        serial_source_fixture_v1(0, &[7]),
        serial_source_fixture_v1(1, &[8]),
    ];
    let (producer, consumer) = serial_copy_products_v1(&canonical_sources, &canonical);
    assert_eq!(producer, consumer);

    let mut changed_comparison = canonical.clone();
    changed_comparison[0].left = serial_frame_v1(&[6]).expect("alternate valid magnitude");
    validate_serial_comparison_v1(&changed_comparison[0])
        .expect("local leaf inequality still holds");
    let (producer, changed_consumer) =
        serial_copy_products_v1(&canonical_sources, &changed_comparison);
    assert_ne!(
        producer, changed_consumer,
        "four-lane serial copy terminals bind comparator values to sources"
    );

    let mut shadow_sources = canonical_sources.clone();
    shadow_sources[0].frame = serial_frame_v1(&[6]).expect("alternate source frame");
    let (shadow_producer, shadow_consumer) =
        serial_copy_products_v1(&shadow_sources, &changed_comparison);
    assert_eq!(
        shadow_producer, shadow_consumer,
        "the copy bus alone intentionally sees a self-consistent shadow"
    );
    let canonical_row = build_zk_x509_rfc5280_serial_source_rows_v1(&canonical_sources[0])
        .expect("canonical source rows");
    let mut shadow_row = canonical_row[1];
    shadow_row[BASE_VALUE] = F(6);
    shadow_row[SERIAL_SOURCE_QUERY_VALUE] = F(6);
    write_u8_bits_v1(&mut shadow_row, BASE_BYTE_BITS, 6);
    shadow_row[SERIAL_SOURCE_FIRST_INVERSE] = F(6).inv().expect("nonzero");
    let table_factor = serial_byte_lookup_factor_v1(
        canonical_row[1][BASE_DOCUMENT],
        canonical_row[1][BASE_ADDRESS],
        canonical_row[1][SERIAL_SOURCE_QUERY_VALUE],
        0,
        challenges_v1(),
    );
    let shadow_query_factor = serial_byte_lookup_factor_v1(
        shadow_row[BASE_DOCUMENT],
        shadow_row[BASE_ADDRESS],
        shadow_row[SERIAL_SOURCE_QUERY_VALUE],
        0,
        challenges_v1(),
    );
    assert_ne!(
        table_factor, shadow_query_factor,
        "DER-byte lookup rejects a value-mutated self-consistent shadow"
    );
}

#[test]
fn source_address_and_node_span_mutations_break_der_lookup_keys() {
    let source = serial_source_fixture_v1(0, &[0xff]);
    let rows = build_zk_x509_rfc5280_serial_source_rows_v1(&source).expect("canonical source rows");
    let canonical = rows[1];
    let mut moved = canonical;
    moved[BASE_START] = moved[BASE_START].add(F::ONE);
    moved[BASE_CONTENT_START] = moved[BASE_CONTENT_START].add(F::ONE);
    moved[BASE_CONTENT_END] = moved[BASE_CONTENT_END].add(F::ONE);
    moved[BASE_ADDRESS] = moved[BASE_ADDRESS].add(F::ONE);
    assert_ne!(
        serial_node_lookup_factor_v1(&canonical, 0, challenges_v1()),
        serial_node_lookup_factor_v1(&moved, 0, challenges_v1()),
        "a self-consistently moved source span no longer matches the DER node table"
    );
    assert_ne!(
        serial_byte_lookup_factor_v1(
            canonical[BASE_DOCUMENT],
            canonical[BASE_ADDRESS],
            canonical[SERIAL_SOURCE_QUERY_VALUE],
            0,
            challenges_v1(),
        ),
        serial_byte_lookup_factor_v1(
            moved[BASE_DOCUMENT],
            moved[BASE_ADDRESS],
            moved[SERIAL_SOURCE_QUERY_VALUE],
            0,
            challenges_v1(),
        ),
        "a moved content address no longer matches the DER byte table"
    );
}

fn assert_serial_group_satisfied_v1(
    comparison: &ZkX509Rfc5280SerialComparisonV1,
    _crl_entries: usize,
    group: usize,
) {
    let rows =
        build_zk_x509_rfc5280_serial_comparison_rows_v1(comparison).expect("canonical serial rows");
    let schedule =
        compile_zk_x509_rfc5280_stark_fixed_schedule_v1(ZkX509Rfc5280StarkShapeV1::default())
            .expect("serial schedule");
    let start = schedule.starts[ZkX509Rfc5280StarkFamilyV1::SerialCompare as usize]
        + group * SERIAL_COMPARISON_WIDTH_V1 * SERIAL_COMPARISON_PHASES_V1;
    for (offset, row) in rows.iter().copied().enumerate() {
        for phase in 0..SERIAL_COMPARISON_PHASES_V1 {
            let physical_offset = offset * SERIAL_COMPARISON_PHASES_V1 + phase;
            let fixed = schedule
                .fixed_row(start + physical_offset)
                .expect("verifier-fixed serial row");
            let current = normalized_row_v1(row, &fixed);
            let next = if phase + 1 == SERIAL_COMPARISON_PHASES_V1 {
                rows.get(offset + 1).copied().unwrap_or(row)
            } else {
                row
            };
            let (current_aux, next_aux) = serial_comparator_aux_v1(&current);
            let residues = evaluate_zk_x509_rfc5280_stark_residues_v1(
                &current,
                &next,
                &current_aux,
                &next_aux,
                &fixed,
                der_challenges_v1(),
                challenges_v1(),
                terminal_claims_v1(),
            )
            .expect("serial evaluator");
            assert!(
                residues.iter().all(|residue| *residue == F::ZERO),
                "serial group {group} logical offset {offset} phase {phase} \
                     must satisfy every residue"
            );
        }
    }
}

#[test]
fn adjacent_order_handles_length_boundary_and_equal_prefix() {
    let boundary = canonical_serial_comparisons_v1(&[0x7f], &[vec![0xff], vec![0x01, 0x00]])
        .expect("0xff is less than 0x0100 by unsigned magnitude");
    assert_eq!(boundary.len(), 3);
    assert_eq!(
        boundary[2].kind,
        ZkX509Rfc5280SerialComparisonKindV1::AdjacentStrictOrder
    );
    assert_serial_group_satisfied_v1(&boundary[2], 2, 2);

    let equal_prefix =
        canonical_serial_comparisons_v1(&[0x02], &[vec![0x01, 0xfe], vec![0x01, 0xff]])
            .expect("equal-prefix magnitudes are ordered by first differing byte");
    assert_serial_group_satisfied_v1(&equal_prefix[2], 2, 2);
}

#[test]
fn duplicate_descending_and_noncanonical_padding_reject() {
    assert_eq!(
        canonical_serial_comparisons_v1(&[7], &[vec![8], vec![8]]),
        Err(ZkX509Rfc5280StarkErrorV1::Semantic)
    );
    assert_eq!(
        canonical_serial_comparisons_v1(&[7], &[vec![9], vec![8]]),
        Err(ZkX509Rfc5280StarkErrorV1::Semantic)
    );

    let mut comparison = canonical_serial_comparisons_v1(&[7], &[vec![8], vec![9]])
        .expect("canonical manifest")
        .pop()
        .expect("adjacent comparison");
    comparison.right[ZK_X509_MAX_SERIAL_BYTES_V1] = 1;
    assert_eq!(
        validate_serial_comparison_v1(&comparison),
        Err(ZkX509Rfc5280StarkErrorV1::Semantic),
        "inactive padded bytes are canonical zeros"
    );
    assert_eq!(
        serial_frame_v1(&[0, 1]),
        Err(ZkX509Rfc5280StarkErrorV1::Semantic),
        "magnitude frames cannot carry a leading zero"
    );
}

#[test]
fn dropped_and_reordered_comparators_fail_exact_manifest_and_fixed_schedule() {
    let revoked = vec![vec![8], vec![9], vec![10]];
    let manifest = canonical_serial_comparisons_v1(&[7], &revoked).expect("canonical manifest");
    assert_eq!(manifest.len(), 5);

    let mut dropped = manifest.clone();
    dropped.remove(1);
    assert_eq!(
        validate_serial_comparison_manifest_v1(&[7], &revoked, &dropped),
        Err(ZkX509Rfc5280StarkErrorV1::Semantic)
    );
    let mut reordered = manifest.clone();
    reordered.swap(0, 1);
    assert_eq!(
        validate_serial_comparison_manifest_v1(&[7], &revoked, &reordered),
        Err(ZkX509Rfc5280StarkErrorV1::Semantic)
    );

    let mut shape = maximum_private_shape_v1();
    shape.crl_entries = 3;
    refresh_private_shape_derived_rows_v1(&mut shape);
    shape.serial_rows -= 1;
    assert_eq!(shape.validate(), Err(ZkX509Rfc5280StarkErrorV1::Shape));

    let comparison = &manifest[2];
    let rows =
        build_zk_x509_rfc5280_serial_comparison_rows_v1(comparison).expect("adjacent serial rows");
    let schedule =
        compile_zk_x509_rfc5280_stark_fixed_schedule_v1(ZkX509Rfc5280StarkShapeV1::default())
            .expect("serial schedule");
    let serial_start = schedule.starts[ZkX509Rfc5280StarkFamilyV1::SerialCompare as usize];
    let wrong_fixed = schedule
        .fixed_row(serial_start + SERIAL_COMPARISON_PHASES_V1 - 1)
        .expect("first leaf comparator fixed row");
    let current = normalized_row_v1(rows[0], &wrong_fixed);
    let (current_aux, next_aux) = serial_comparator_aux_v1(&current);
    let residues = evaluate_zk_x509_rfc5280_stark_residues_v1(
        &current,
        &rows[1],
        &current_aux,
        &next_aux,
        &wrong_fixed,
        der_challenges_v1(),
        challenges_v1(),
        terminal_claims_v1(),
    )
    .expect("reordered comparator evaluator");
    assert!(
        residues.iter().any(|residue| *residue != F::ZERO),
        "an adjacent-order row cannot occupy a leaf-comparison slot"
    );
}

#[test]
fn first_difference_and_state_transition_mutations_are_detected() {
    let manifest = canonical_serial_comparisons_v1(&[7], &[vec![0xff], vec![0x01, 0x00]])
        .expect("canonical boundary manifest");
    let comparison = &manifest[2];
    let mut rows = build_zk_x509_rfc5280_serial_comparison_rows_v1(comparison)
        .expect("canonical comparator rows");
    assert_eq!(rows[0][SERIAL_LESS], F::ONE);
    rows[0][SERIAL_LESS] = F::ZERO;

    let schedule =
        compile_zk_x509_rfc5280_stark_fixed_schedule_v1(ZkX509Rfc5280StarkShapeV1::default())
            .expect("serial schedule");
    let start = schedule.starts[ZkX509Rfc5280StarkFamilyV1::SerialCompare as usize]
        + 2 * SERIAL_COMPARISON_WIDTH_V1 * SERIAL_COMPARISON_PHASES_V1;
    let fixed = schedule
        .fixed_row(start + SERIAL_COMPARISON_PHASES_V1 - 1)
        .expect("adjacent comparator fixed row");
    let current = normalized_row_v1(rows[0], &fixed);
    let (current_aux, next_aux) = serial_comparator_aux_v1(&current);
    let residues = evaluate_zk_x509_rfc5280_stark_residues_v1(
        &current,
        &rows[1],
        &current_aux,
        &next_aux,
        &fixed,
        der_challenges_v1(),
        challenges_v1(),
        terminal_claims_v1(),
    )
    .expect("mutated comparator evaluator");
    assert!(
        residues.iter().any(|residue| *residue != F::ZERO),
        "the first-difference success bit is algebraically linked"
    );

    // Use an equal-length pair with an equal first payload byte so the
    // canonical prefix state entering the second payload row is one.
    // The former boundary fixture had already transitioned to zero on its
    // length row, making a write of zero a no-op rather than a mutation.
    let state_manifest =
        canonical_serial_comparisons_v1(&[7], &[vec![0x01, 0x02], vec![0x01, 0x03]])
            .expect("canonical equal-prefix manifest");
    let mut rows = build_zk_x509_rfc5280_serial_comparison_rows_v1(&state_manifest[2])
        .expect("canonical equal-prefix comparator rows");
    assert_eq!(rows[0][BASE_STATE_AFTER], F::ONE);
    assert_eq!(rows[1][BASE_STATE_BEFORE], F::ONE);
    rows[1][BASE_STATE_BEFORE] = F::ZERO;
    let current = normalized_row_v1(rows[0], &fixed);
    let (current_aux, next_aux) = serial_comparator_aux_v1(&current);
    let residues = evaluate_zk_x509_rfc5280_stark_residues_v1(
        &current,
        &rows[1],
        &current_aux,
        &next_aux,
        &fixed,
        der_challenges_v1(),
        challenges_v1(),
        terminal_claims_v1(),
    )
    .expect("mutated transition evaluator");
    assert!(
        residues.iter().any(|residue| *residue != F::ZERO),
        "prefix state cannot be reset between comparator rows"
    );
}

#[test]
fn proof_rows_reject_zero_oversized_alias_leading_zero_and_inactive_bytes() {
    let mut comparisons =
        canonical_serial_comparisons_v1(&[7], &[vec![8]]).expect("canonical comparison");
    let comparison = comparisons.remove(0);
    let canonical =
        build_zk_x509_rfc5280_serial_comparison_rows_v1(&comparison).expect("canonical rows");
    let schedule =
        compile_zk_x509_rfc5280_stark_fixed_schedule_v1(ZkX509Rfc5280StarkShapeV1::default())
            .expect("serial schedule");
    let start = schedule.starts[ZkX509Rfc5280StarkFamilyV1::SerialCompare as usize];

    let rejects = |rows: &[ZkX509Rfc5280StarkBaseRowV1], offset: usize, label: &str| {
        let fixed = schedule
            .fixed_row(
                start + offset * SERIAL_COMPARISON_PHASES_V1 + SERIAL_COMPARISON_PHASES_V1 - 1,
            )
            .expect("fixed comparator row");
        let next = rows.get(offset + 1).unwrap_or(&rows[offset]);
        let current = normalized_row_v1(rows[offset], &fixed);
        let (current_aux, next_aux) = serial_comparator_aux_v1(&current);
        let residues = evaluate_zk_x509_rfc5280_stark_residues_v1(
            &current,
            next,
            &current_aux,
            &next_aux,
            &fixed,
            der_challenges_v1(),
            challenges_v1(),
            terminal_claims_v1(),
        )
        .expect("mutated comparator evaluator");
        assert!(
            residues.iter().any(|residue| *residue != F::ZERO),
            "{label} must violate an algebraic comparator constraint"
        );
    };

    let mut zero_length = canonical.clone();
    zero_length[0][BASE_A] = F::ZERO;
    zero_length[0][SERIAL_LEFT_LENGTH] = F::ZERO;
    write_u8_bits_v1(&mut zero_length[0], SERIAL_LEFT_BITS, 0);
    rejects(&zero_length, 0, "zero length");

    let mut oversized_length = canonical.clone();
    oversized_length[0][BASE_A] = F(21);
    oversized_length[0][SERIAL_LEFT_LENGTH] = F(21);
    write_u8_bits_v1(&mut oversized_length[0], SERIAL_LEFT_BITS, 21);
    rejects(&oversized_length, 0, "length 21");

    let mut leading_zero = canonical.clone();
    leading_zero[1][BASE_A] = F::ZERO;
    leading_zero[1][BASE_INVERSE] = F::ZERO;
    write_u8_bits_v1(&mut leading_zero[1], SERIAL_LEFT_BITS, 0);
    rejects(&leading_zero, 1, "leading zero");

    let mut inactive_nonzero = canonical.clone();
    let last = SERIAL_COMPARISON_WIDTH_V1 - 1;
    inactive_nonzero[last][BASE_A] = F::ONE;
    inactive_nonzero[last][BASE_B] = F::ONE;
    write_u8_bits_v1(&mut inactive_nonzero[last], SERIAL_LEFT_BITS, 1);
    write_u8_bits_v1(&mut inactive_nonzero[last], SERIAL_RIGHT_BITS, 1);
    rejects(&inactive_nonzero, last, "nonzero inactive padding");

    let mut length_alias = canonical;
    length_alias[last][SERIAL_LEFT_LENGTH] = F(2);
    rejects(&length_alias, last, "value-preserving length/padding alias");
}
