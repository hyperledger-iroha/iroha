//! Codec controls for every staged owner. The labelled stand-in proof and claim
//! bytes never enter a session restore, a verifier or a monetary owner.

use super::*;
use crate::a_relation::native::{archive, receive, refresh, send};

/// Run one control for all four owners.
macro_rules! every_owner {
    ($control:ident) => {
        $control::<send::Relation>();
        $control::<refresh::Relation>();
        $control::<receive::Relation>();
        $control::<archive::Relation>();
    };
}

fn layout<O: StagedRelation>(
    kind: CheckpointKind,
    stage: usize,
    a_stages: usize,
    proof_bytes: usize,
) -> Result<CheckpointLayout, Error> {
    CheckpointLayout::new::<O>(kind, stage, a_stages, [1; 32], [2; 32], proof_bytes)
}

fn payload<O: StagedRelation>(layout: &CheckpointLayout) -> Payload<O> {
    Payload {
        version: 1,
        kind: layout.kind.tag(),
        stage: layout.stage,
        descriptor_digest: layout.descriptor_digest,
        verifying_key_digest: layout.verifying_key_digest,
        source_context: [3; 32],
        proof: vec![4; layout.proof_bytes()],
        accumulator: [5; ACCUMULATOR_BYTES],
        owner: PhantomData,
    }
}

fn encoded<O: StagedRelation>(layout: &CheckpointLayout) -> Vec<u8> {
    let proof = vec![4; layout.proof_bytes()];
    Payload::<O>::encode(layout, [3; 32], proof, [5; ACCUMULATOR_BYTES]).unwrap()
}

fn read_refusal_preserves_original_and_exact_retry<O: StagedRelation>() {
    for a_stages in O::A_STAGES {
        for kind in [CheckpointKind::A, CheckpointKind::W] {
            let layout = layout::<O>(kind, 0, *a_stages, 64).unwrap();
            let bytes = encoded::<O>(&layout);
            for limits in [
                norito::DecodeLimits::new(usize::MAX, 0, usize::MAX, usize::MAX, 64),
                norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64),
            ] {
                let error = norito::with_decode_limits_scope(limits, || {
                    Payload::<O>::decode(&bytes, &layout)
                })
                .err()
                .expect("actual enclosing decoder refusal");
                let Error::DecodeResource(ref original) = error else {
                    panic!("lost original checkpoint refusal: {error:?}")
                };
                assert_eq!(
                    original.kind(),
                    norito::core::DecodeLocalRefusalKind::EnclosingLimit
                );
                assert_eq!(error.clone(), error);
                assert!(!error.is_cancelled());
                assert!(std::error::Error::source(&error).is_some());
                let restored = Payload::<O>::decode(&bytes, &layout).unwrap();
                assert_eq!(norito::encode_canonical(&restored).unwrap(), bytes);
                // Exact extent is checked before a decoder observer is entered.
                assert!(matches!(
                    norito::with_decode_limits_scope(limits, || {
                        Payload::<O>::decode(&bytes[..bytes.len() - 1], &layout)
                    }),
                    Err(Error::Input)
                ));
            }
            let mut invalid = payload::<O>(&layout);
            invalid.version = 2;
            let invalid = norito::encode_canonical(&invalid).unwrap();
            assert!(matches!(
                Payload::<O>::decode(&invalid, &layout),
                Err(Error::Input)
            ));
            let mut bad_header = bytes;
            bad_header[0] ^= 1;
            assert!(matches!(
                Payload::<O>::decode(&bad_header, &layout),
                Err(Error::Input)
            ));
        }
    }
}

#[test]
fn checkpoint_read_refusal_preserves_original_and_exact_retry() {
    every_owner!(read_refusal_preserves_original_and_exact_retry);
}

fn layouts_cover_exactly_the_compiled_stages<O: StagedRelation>() {
    for &a_stages in O::A_STAGES {
        for stage in 0..a_stages {
            let layout = layout::<O>(CheckpointKind::A, stage, a_stages, 8480).unwrap();
            assert_eq!(layout.kind(), CheckpointKind::A);
            assert_eq!(layout.stage(), u32::try_from(stage).unwrap());
            assert_eq!(layout.proof_bytes(), 8480);
            assert!(layout.payload_bytes() > 8480 + ACCUMULATOR_BYTES);
        }
        for stage in 0..a_stages - 1 {
            assert!(layout::<O>(CheckpointKind::W, stage, a_stages, 4096).is_ok());
        }
        assert!(layout::<O>(CheckpointKind::A, a_stages, a_stages, 8480).is_err());
        assert!(layout::<O>(CheckpointKind::W, a_stages - 1, a_stages, 4096).is_err());
        for bytes in [0, usize::MAX] {
            assert!(layout::<O>(CheckpointKind::A, 0, a_stages, bytes).is_err());
        }
    }
    // Only the compiled schedules define a checkpoint domain.
    for a_stages in (0..=12).filter(|count| !O::A_STAGES.contains(count)) {
        assert!(layout::<O>(CheckpointKind::A, 0, a_stages, 8480).is_err());
    }
}

#[test]
fn counting_layout_preserves_every_fixed_stage_and_rejects_overflow() {
    assert_eq!(send::Relation::A_STAGES, [2, 3]);
    assert_eq!(refresh::Relation::A_STAGES, [4, 7]);
    assert_eq!(receive::Relation::A_STAGES, [5]);
    assert_eq!(archive::Relation::A_STAGES, [9, 8]);
    every_owner!(layouts_cover_exactly_the_compiled_stages);
}

fn metadata_selects_nothing_else<O: StagedRelation>() {
    let a_stages = O::A_STAGES[0];
    // The preceding A ordinal stays valid for the cross-stage control.
    let stage = a_stages - 1;
    let layout = layout::<O>(CheckpointKind::A, stage, a_stages, 32).unwrap();
    let original = encoded::<O>(&layout);
    assert_eq!(
        original,
        norito::encode_canonical(&payload::<O>(&layout)).unwrap()
    );
    assert!(Payload::<O>::decode(&original, &layout).is_ok());
    let changes: [fn(&mut Payload<O>); 7] = [
        |p| p.version = 2,
        |p| p.kind = 1,
        |p| p.stage -= 1,
        |p| p.stage += 1,
        |p| p.descriptor_digest[0] ^= 1,
        |p| p.verifying_key_digest[0] ^= 1,
        |p| {
            p.proof.pop();
        },
    ];
    for (index, change) in changes.into_iter().enumerate() {
        let mut changed = payload::<O>(&layout);
        change(&mut changed);
        // Re-encoding gives the changed metadata a genuine codec checksum.
        let changed = norito::encode_canonical(&changed).unwrap();
        assert!(
            matches!(Payload::<O>::decode(&changed, &layout), Err(Error::Input)),
            "mutation {index}"
        );
    }
    for proof_bytes in [31, 33] {
        assert!(matches!(
            Payload::<O>::encode(
                &layout,
                [3; 32],
                vec![4; proof_bytes],
                [5; ACCUMULATOR_BYTES]
            ),
            Err(Error::Input)
        ));
    }
    let mut trailing = original.clone();
    trailing.push(0);
    assert!(Payload::<O>::decode(&trailing, &layout).is_err());
    assert!(Payload::<O>::decode(&original[..original.len() - 1], &layout).is_err());
}

#[test]
fn canonical_payload_metadata_cannot_select_another_stage_key_or_length() {
    every_owner!(metadata_selects_nothing_else);
}

#[test]
fn every_owner_keeps_its_own_frame_identity_and_the_declared_field_order() {
    // The same fields declared per owner fix both the frame name and the bytes.
    macro_rules! declared {
        ($owner:ty, $name:literal) => {{
            #[derive(NoritoSerialize, NoritoSchema)]
            #[norito_schema(name = $name)]
            struct Declared {
                version: u16,
                kind: u8,
                stage: u32,
                descriptor_digest: [u8; 32],
                verifying_key_digest: [u8; 32],
                source_context: [u8; 32],
                proof: Vec<u8>,
                accumulator: [u8; ACCUMULATOR_BYTES],
            }
            let a_stages = <$owner>::A_STAGES[0];
            let layout = layout::<$owner>(CheckpointKind::W, 0, a_stages, 32).unwrap();
            let bytes = encoded::<$owner>(&layout);
            let declared = Declared {
                version: 1,
                kind: 1,
                stage: 0,
                descriptor_digest: [1; 32],
                verifying_key_digest: [2; 32],
                source_context: [3; 32],
                proof: vec![4; 32],
                accumulator: [5; ACCUMULATOR_BYTES],
            };
            assert_eq!(bytes, norito::encode_canonical(&declared).unwrap());
            (layout, bytes)
        }};
    }
    let frames = [
        declared!(send::Relation, "iroha.kagemusha.native.send.checkpoint.v1"),
        declared!(
            refresh::Relation,
            "iroha.kagemusha.native.refresh.checkpoint.v1"
        ),
        declared!(
            receive::Relation,
            "iroha.kagemusha.native.receive.checkpoint.v1"
        ),
        declared!(
            archive::Relation,
            "iroha.kagemusha.native.archive.checkpoint.v1"
        ),
    ];
    // Equal metadata and length do not let one owner read another owner's frame.
    for (index, (layout, bytes)) in frames.iter().enumerate() {
        assert_eq!(
            Payload::<send::Relation>::decode(bytes, layout).is_ok(),
            index == 0
        );
        assert_eq!(
            Payload::<refresh::Relation>::decode(bytes, layout).is_ok(),
            index == 1
        );
        assert_eq!(
            Payload::<receive::Relation>::decode(bytes, layout).is_ok(),
            index == 2
        );
        assert_eq!(
            Payload::<archive::Relation>::decode(bytes, layout).is_ok(),
            index == 3
        );
    }
}
