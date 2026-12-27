//! Immutable raw artifact staging under its separately selected runtime service.

use super::*;

/// Maximum complete artifact bytes, including the exact C10 header and code sections.
pub const MAX_CARRIER_ARTIFACT_BYTES_V1: usize = 1_048_576;

isi! {
    /// Stage exact restricted-profile raw code without granting invocation or activation authority.
    #[derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)]
    #[norito(deny_unknown_fields)]
    #[norito_schema(name = "iroha_data_model::isi::runtime_carrier::StageRuntimeCarrierArtifactV1")]
    pub struct StageRuntimeCarrierArtifactV1 {
        /// Exact source data space and domain-separated hash of the complete artifact.
        pub artifact_id: crate::smart_contract::ContractArtifactId,
        /// Complete ABI V1 C10 carrier image, raw main entrypoint without CNTR or debug sections.
        pub code: Vec<u8>,
    }
}

impl crate::seal::Instruction for StageRuntimeCarrierArtifactV1 {}
impl StageRuntimeCarrierArtifactV1 {
    /// Immutable wire identity of the independent artifact staging addition.
    pub const WIRE_ID: &'static str = "iroha.runtime.generic_carrier.stage_artifact.v1";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staging_payload_and_tolerant_instruction_envelope_roundtrip() {
        let instruction = StageRuntimeCarrierArtifactV1 {
            artifact_id: crate::smart_contract::ContractArtifactId::new(
                iroha_model_base::topology::DataSpaceId::new(71),
                iroha_crypto::Hash::new(b"full artifact"),
            ),
            code: vec![0, 1, 2, 3],
        };
        let encoded = norito::encode_canonical(&instruction).unwrap();
        assert_eq!(
            norito::decode_canonical::<StageRuntimeCarrierArtifactV1>(&encoded).unwrap(),
            instruction
        );
        let envelope: InstructionBox = instruction.into();
        assert_eq!(
            instruction_wire_id(&envelope),
            Some(StageRuntimeCarrierArtifactV1::WIRE_ID)
        );
        let encoded = norito::encode_canonical(&envelope).unwrap();
        assert_eq!(
            norito::decode_canonical::<InstructionBox>(&encoded).unwrap(),
            envelope
        );
    }

    /// A carrier frame whose code length prefix declares `declared` bytes while it holds `CODE`,
    /// and the instruction frame that carries it.
    fn declared_code_frames(declared: u64) -> (Vec<u8>, Vec<u8>) {
        const CODE: usize = 16_384;
        let mut frame = norito::encode_canonical(&StageRuntimeCarrierArtifactV1 {
            artifact_id: crate::smart_contract::ContractArtifactId::new(
                iroha_model_base::topology::DataSpaceId::new(71),
                iroha_crypto::Hash::new(b"carrying frame budget"),
            ),
            code: vec![0xA5; CODE],
        })
        .unwrap();
        let size = norito::core::Header::SIZE;
        let length = usize::try_from(u64::from_le_bytes(
            frame[size - 17..size - 9].try_into().unwrap(),
        ))
        .unwrap();
        let payload = frame.len() - length;
        // The code is the last field; its sequence count is the u64 just before its bytes.
        let count = frame.len() - CODE - 8;
        assert_eq!(
            frame[count..count + 8],
            u64::try_from(CODE).unwrap().to_le_bytes()
        );
        frame[count..count + 8].copy_from_slice(&declared.to_le_bytes());
        let checksum = norito::core::hardware_crc64(&frame[payload..]);
        frame[size - 9..size - 1].copy_from_slice(&checksum.to_le_bytes());
        let carrying = norito::encode_canonical(&InstructionBox::from(
            OpaqueInstructionV1::new(StageRuntimeCarrierArtifactV1::WIRE_ID, frame.clone())
                .unwrap(),
        ))
        .unwrap();
        (frame, carrying)
    }

    // B15 (review finding 1): the carried frame declares more code than the remaining budget of
    // the instruction frame that carries it, but no more than its own canonical budget admits.
    // Alone it is merely invalid, so its tolerant registration keeps it opaque. Carried, the
    // carrying frame's budget refuses: that frame fails, with or without an outer observer.
    // Before, an outer observer made the tolerant decoder report that refusal as its own frame's
    // invalidity and keep the envelope opaque, so the carrying frame decoded.
    #[test]
    fn a_carrying_frames_budget_refusal_is_never_an_opaque_envelope() {
        let refused = |carrying: &[u8]| {
            norito::decode_canonical::<InstructionBox>(carrying)
                .err()
                .is_some_and(|error| error.decode_resource_error().is_some())
        };
        let (frame, carrying) = (16_384_u64..=8 * 16_500)
            .rev()
            .step_by(64)
            .map(declared_code_frames)
            .find(|(frame, carrying)| {
                norito::decode_canonical::<StageRuntimeCarrierArtifactV1>(frame)
                    .err()
                    .is_some_and(|error| error.decode_resource_error().is_none())
                    && refused(carrying)
            })
            .expect("a declared length that only the carrying frame's budget refuses");
        let alone = decode_instruction_envelope(StageRuntimeCarrierArtifactV1::WIRE_ID, &frame)
            .expect("alone, an invalid tolerant frame is an opaque envelope");
        assert!(alone.as_opaque().is_some());
        let observed = norito::core::classify_decode_attempt(|| {
            norito::decode_canonical::<InstructionBox>(&carrying)
        })
        .expect_err("the carrying frame's refusal survives an outer observer");
        assert_eq!(
            observed.kind(),
            norito::core::DecodeAttemptErrorKind::Invalid
        );
        assert!(observed.into_error().decode_resource_error().is_some());
    }

    // B15 (Ruling 51, finding 1): the carried frame declares more code than its own canonical
    // budget and the carrying frame's both admit. It is invalid in itself, so main keeps it opaque
    // whether or not an outer observer encloses the decode, and so does this unit: the carried
    // frame's own refusal takes precedence over the carrying frame's. The second cut let an outer
    // observer meet the carrying frame's refusal first, which failed the carrying frame.
    #[test]
    fn a_frame_invalid_in_itself_stays_opaque_when_its_carrier_also_refuses() {
        let declared = u64::MAX >> 8;
        let (frame, carrying) = declared_code_frames(declared);
        // No frame-derived limit admits the declared length, the carrying frame's included.
        let limits = norito::canonical_decode_limits(carrying.len());
        assert!(declared > u64::try_from(limits.max_field_bytes()).unwrap());
        assert!(declared > u64::try_from(limits.max_sequence_elements()).unwrap());
        assert!(
            norito::decode_canonical::<StageRuntimeCarrierArtifactV1>(&frame)
                .err()
                .is_some_and(|error| error.decode_resource_error().is_some()),
            "alone, its own canonical budget refuses it"
        );
        let plain = norito::decode_canonical::<InstructionBox>(&carrying)
            .expect("without an observer the carried frame is an opaque envelope");
        assert!(plain.as_opaque().is_some());
        let observed = norito::core::classify_decode_attempt(|| {
            norito::decode_canonical::<InstructionBox>(&carrying)
        })
        .expect("under an outer observer the carried frame is an opaque envelope");
        assert!(observed.as_opaque().is_some());
    }

    /// The carried frame of [`declared_code_frames`] marked zstd-compressed with `expanded`
    /// declared payload bytes, and the instruction frame that carries it. Its payload is not zstd
    /// data: nothing reaches decompression when the header decides first.
    fn compressed_code_frames(expanded: u64) -> (Vec<u8>, Vec<u8>) {
        let (mut frame, _) = declared_code_frames(16_384);
        let size = norito::core::Header::SIZE;
        frame[size - 18] = norito::core::Compression::Zstd as u8;
        frame[size - 17..size - 9].copy_from_slice(&expanded.to_le_bytes());
        let carrying = norito::encode_canonical(&InstructionBox::from(
            OpaqueInstructionV1::new(StageRuntimeCarrierArtifactV1::WIRE_ID, frame.clone())
                .unwrap(),
        ))
        .unwrap();
        (frame, carrying)
    }

    // B15 (Ruling 51, finding 2): a compressed tolerant frame declares an expansion that one node's
    // configured archive cap refuses and another's admits. Expanded first, the narrower cap refused
    // it before any charge (ArchiveLengthExceeded: an invalid frame, kept opaque). Under the wider
    // cap the expansion was charged to the budgets and stayed charged to the carrying frame after
    // the frame was found invalid, so an expansion close to or beyond the carrying frame's
    // remaining budget failed the carrying frame: two honest nodes decoded the same instruction
    // differently. Main's decoders fail this test too. A compressed frame is never canonical, so it
    // is now opaque before anything is expanded, under either cap and either observer. The cap is
    // process configuration, so this test sets it in a child process of its own.
    #[test]
    fn a_compressed_tolerant_frame_is_opaque_whatever_the_archive_cap() {
        /// Restore the process cap even when an assertion fails in the child.
        struct RestoreCap(u64);
        impl Drop for RestoreCap {
            fn drop(&mut self) {
                norito::core::set_max_archive_len(self.0);
            }
        }
        const CHILD: &str = "IROHA_DATA_MODEL_COMPRESSED_TOLERANT_CAP_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("a_compressed_tolerant_frame_is_opaque_whatever_the_archive_cap")
                .arg("--test-threads=1")
                .arg("--nocapture")
                .env(CHILD, "1")
                .output()
                .expect("run the two caps without sharing another test's process");
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let _restore = RestoreCap(norito::core::max_archive_len());
        let carried = u64::try_from(compressed_code_frames(0).1.len()).unwrap();
        // The narrower cap admits the carrying frame; the wider admits every expansion tried.
        let (narrow, wide) = (4 * carried, 64 << 20);
        // From just above the narrower cap to beyond the carried frame's own allocation budget,
        // which covers the expansions only the carrying frame's remaining budget refuses.
        let mut tried = 0_usize;
        for expanded in (narrow + 1..=80 * carried).step_by(64) {
            let (_, carrying) = compressed_code_frames(expanded);
            for cap in [narrow, wide] {
                norito::core::set_max_archive_len(cap);
                let plain = norito::decode_canonical::<InstructionBox>(&carrying);
                let observed = norito::core::classify_decode_attempt(|| {
                    norito::decode_canonical::<InstructionBox>(&carrying)
                });
                assert!(
                    plain
                        .as_ref()
                        .is_ok_and(|decoded| decoded.as_opaque().is_some())
                        && observed
                            .as_ref()
                            .is_ok_and(|decoded| decoded.as_opaque().is_some()),
                    "expansion {expanded} under cap {cap}: {plain:?} / {observed:?}"
                );
            }
            tried += 1;
        }
        assert!(tried > 1_000);
    }
}
