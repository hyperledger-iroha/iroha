//! Unadmitted DATA controls for the shared terminal checkpoint carrier grammar.
//!
//! No specimen is a proof, a claim, an installed key, a signed inventory or a
//! session. Genuine acceptance and round trips use the maintained Load and Consuming
//! originals in the ignored native tests of `tests/a_*_recursive.rs`.

use super::*;
use crate::a_relation::native::{consuming, load};

/// Run one control for both owners.
macro_rules! every_owner {
    ($control:ident) => {
        $control::<load::Prover>();
        $control::<consuming::Prover>();
    };
}

const CONTEXT: [u8; 32] = [3; 32];

// A bounded grammar specimen only; it never enters a native restore/prover.
fn layout<O: TerminalOwner>() -> TerminalLayout {
    TerminalLayout::new::<O>([1; 32], [2; 32], 64).unwrap()
}

fn data<O: TerminalOwner>() -> Payload<O> {
    Payload {
        version: 1,
        descriptor_digest: [1; 32],
        verifying_key_digest: [2; 32],
        source_context: CONTEXT,
        proof: vec![4; 64],
        accumulator: [5; ACCUMULATOR_BYTES],
        owner: PhantomData,
    }
}

fn encode<O: TerminalOwner>(layout: &TerminalLayout) -> Result<Vec<u8>, Error> {
    Payload::<O>::encode(layout, CONTEXT, vec![4; 64], [5; ACCUMULATOR_BYTES])
}

fn round_trips_exact_bytes<O: TerminalOwner>() {
    // This checks only the carrier grammar. These nonzero DATA bytes are never
    // passed to Session restore, a proof verifier or an accumulator decide.
    let layout = layout::<O>();
    assert_eq!(
        norito::canonical_frame_len(&data::<O>()).unwrap(),
        layout.payload_bytes()
    );
    let bytes = encode::<O>(&layout).unwrap();
    assert_eq!(bytes, norito::encode_canonical(&data::<O>()).unwrap());
    assert_eq!(bytes.len(), layout.payload_bytes());
    let restored = Payload::<O>::decode(&bytes, &layout, CONTEXT).unwrap();
    assert_eq!(restored.version, 1);
    assert_eq!(restored.descriptor_digest, *layout.descriptor_digest());
    assert_eq!(
        restored.verifying_key_digest,
        *layout.verifying_key_digest()
    );
    assert_eq!(restored.source_context, CONTEXT);
    assert_eq!(restored.proof, vec![4; layout.proof_bytes()]);
    assert_eq!(restored.accumulator, [5; ACCUMULATOR_BYTES]);
}

#[test]
fn unadmitted_bounded_data_round_trips_exact_bytes_under_the_counted_layout() {
    every_owner!(round_trips_exact_bytes);
}

fn refuses_substitution<O: TerminalOwner>() {
    let layout = layout::<O>();
    let changes: [fn(&mut Payload<O>); 6] = [
        |p| p.version = 2,
        |p| p.descriptor_digest[0] ^= 1,
        |p| p.verifying_key_digest[0] ^= 1,
        |p| p.source_context[0] ^= 1,
        |p| {
            p.proof.pop();
        },
        |p| p.proof.push(0),
    ];
    for (index, change) in changes.into_iter().enumerate() {
        let mut payload = data::<O>();
        change(&mut payload);
        // Re-encoding gives the mutated DATA a genuine codec checksum; its
        // altered identity must still be refused before proof verification.
        let bytes = norito::encode_canonical(&payload).unwrap();
        assert!(
            matches!(
                Payload::<O>::decode(&bytes, &layout, CONTEXT),
                Err(Error::Input)
            ),
            "mutation {index}"
        );
    }
    // The session's own source context is part of the exact accepted identity.
    let bytes = encode::<O>(&layout).unwrap();
    assert!(matches!(
        Payload::<O>::decode(&bytes, &layout, [9; 32]),
        Err(Error::Input)
    ));
}

#[test]
fn unadmitted_data_cannot_substitute_source_installed_key_or_proof_length() {
    every_owner!(refuses_substitution);
}

fn refuses_malformed_frames<O: TerminalOwner>() {
    let layout = layout::<O>();
    let bytes = encode::<O>(&layout).unwrap();
    let mut extra = bytes.clone();
    extra.push(0);
    for bad in [&[][..], &bytes[..bytes.len() - 1], &extra[..]] {
        assert!(matches!(
            Payload::<O>::decode(bad, &layout, CONTEXT),
            Err(Error::Input)
        ));
    }
    let mut bad_header = bytes;
    bad_header[0] ^= 1;
    assert!(matches!(
        Payload::<O>::decode(&bad_header, &layout, CONTEXT),
        Err(Error::Input)
    ));
}

#[test]
fn bounded_data_frames_refuse_empty_truncated_trailing_and_noncanonical_input() {
    every_owner!(refuses_malformed_frames);
}

fn counts_the_proof_and_the_carried_claim<O: TerminalOwner>() {
    // Metadata/counting only; no zero proof or claim is restored or admitted here.
    let layout = TerminalLayout::new::<O>([1; 32], [2; 32], 8480).unwrap();
    assert_eq!(layout.proof_bytes(), 8480);
    assert!(layout.payload_bytes() > 8480 + ACCUMULATOR_BYTES);
    for bytes in [0, usize::MAX] {
        assert!(matches!(
            TerminalLayout::new::<O>([1; 32], [2; 32], bytes),
            Err(Error::Artifact)
        ));
    }
}

#[test]
fn counting_layout_includes_the_carried_claim_and_refuses_impossible_lengths() {
    every_owner!(counts_the_proof_and_the_carried_claim);
}

fn read_refusal_preserves_original_and_exact_retry<O: TerminalOwner>() {
    // Grammar-only originals never enter a proof verifier or monetary owner.
    let layout = layout::<O>();
    let bytes = encode::<O>(&layout).unwrap();
    for limits in [
        norito::DecodeLimits::new(usize::MAX, 0, usize::MAX, usize::MAX, 64),
        norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64),
    ] {
        let error = norito::with_decode_limits_scope(limits, || {
            Payload::<O>::decode(&bytes, &layout, CONTEXT)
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
        let retried = Payload::<O>::decode(&bytes, &layout, CONTEXT).unwrap();
        assert_eq!(norito::encode_canonical(&retried).unwrap(), bytes);
        // Exact extent is checked before a decoder observer is entered.
        assert!(matches!(
            norito::with_decode_limits_scope(limits, || {
                Payload::<O>::decode(&bytes[..bytes.len() - 1], &layout, CONTEXT)
            }),
            Err(Error::Input)
        ));
    }
}

#[test]
fn checkpoint_read_refusal_preserves_original_and_exact_retry() {
    every_owner!(read_refusal_preserves_original_and_exact_retry);
}

fn output_refuses_another_extent<O: TerminalOwner>() {
    let layout = layout::<O>();
    let original = encode::<O>(&layout).unwrap();
    for delta in [-1_isize, 1] {
        let mut wrong = layout;
        wrong.payload_bytes = wrong.payload_bytes.checked_add_signed(delta).unwrap();
        assert!(matches!(encode::<O>(&wrong), Err(Error::Input)));
        let mut wrong = layout;
        wrong.proof_bytes = wrong.proof_bytes.checked_add_signed(delta).unwrap();
        assert!(matches!(encode::<O>(&wrong), Err(Error::Input)));
    }
    assert_eq!(encode::<O>(&layout).unwrap(), original);
}

#[test]
fn guarded_output_refuses_wrong_extent_and_does_not_consume_original() {
    every_owner!(output_refuses_another_extent);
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
                descriptor_digest: [u8; 32],
                verifying_key_digest: [u8; 32],
                source_context: [u8; 32],
                proof: Vec<u8>,
                accumulator: [u8; ACCUMULATOR_BYTES],
            }
            let bytes = encode::<$owner>(&layout::<$owner>()).unwrap();
            let declared = Declared {
                version: 1,
                descriptor_digest: [1; 32],
                verifying_key_digest: [2; 32],
                source_context: CONTEXT,
                proof: vec![4; 64],
                accumulator: [5; ACCUMULATOR_BYTES],
            };
            assert_eq!(bytes, norito::encode_canonical(&declared).unwrap());
            bytes
        }};
    }
    let loaded = declared!(
        load::Prover,
        "iroha.kagemusha.native.load.terminal_checkpoint.v1"
    );
    let consumed = declared!(
        consuming::Prover,
        "iroha.kagemusha.native.consuming.terminal_checkpoint.v1"
    );
    // Equal metadata and length do not let one owner read the other owner's frame.
    let shared = layout::<load::Prover>();
    assert_eq!(shared, layout::<consuming::Prover>());
    assert!(Payload::<load::Prover>::decode(&consumed, &shared, CONTEXT).is_err());
    assert!(Payload::<consuming::Prover>::decode(&loaded, &shared, CONTEXT).is_err());
}

fn rejects_a_staged_payload<O: TerminalOwner>(retired: impl Fn(u8, u32) -> Vec<u8>) {
    let layout = layout::<O>();
    for (kind, stage) in [(0, 0), (1, 0), (0, 1)] {
        let bytes = retired(kind, stage);
        assert_ne!(
            bytes.len(),
            layout.payload_bytes(),
            "retired layout kind {kind} stage {stage}"
        );
        assert!(
            matches!(
                Payload::<O>::decode(&bytes, &layout, CONTEXT),
                Err(Error::Input)
            ),
            "retired layout kind {kind} stage {stage}"
        );
    }
}

#[test]
fn terminal_checkpoint_rejects_every_retired_split_layout() {
    // Explicitly retained only as denylist specimens. No old decoder exists: the
    // split A1/W0/A2 carrier tagged each payload with its A or W kind and stage.
    macro_rules! retired {
        ($name:literal) => {{
            #[derive(NoritoSerialize, NoritoSchema)]
            #[norito_schema(name = $name)]
            struct RetiredStageData {
                version: u16,
                kind: u8,
                stage: u32,
                descriptor_digest: [u8; 32],
                verifying_key_digest: [u8; 32],
                source_context: [u8; 32],
                proof: Vec<u8>,
                accumulator: [u8; ACCUMULATOR_BYTES],
            }
            |kind, stage| {
                norito::encode_canonical(&RetiredStageData {
                    version: 1,
                    kind,
                    stage,
                    descriptor_digest: [1; 32],
                    verifying_key_digest: [2; 32],
                    source_context: CONTEXT,
                    proof: vec![4; 64],
                    accumulator: [5; ACCUMULATOR_BYTES],
                })
                .unwrap()
            }
        }};
    }
    rejects_a_staged_payload::<load::Prover>(retired!("iroha.kagemusha.native.load.checkpoint.v1"));
    rejects_a_staged_payload::<consuming::Prover>(retired!(
        "iroha.kagemusha.native.consuming.checkpoint.v1"
    ));
}
