//! The store frames are made from the public fixtures, which the export tool wrote.
use super::*;

const FIXTURES: [&[u8]; 3] = [
    include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sumeragi/taira-adoption/1.norito"
    )),
    include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sumeragi/taira-adoption/2.norito"
    )),
    include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sumeragi/taira-adoption/3.norito"
    )),
];

fn exported(height: u64) -> SumeragiFinalityProof {
    let bytes = FIXTURES[usize::try_from(height).unwrap() - 1];
    norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))
        .unwrap()
}

/// The frame as the old release stored it: the same block with the old signature container.
fn stored(height: u64) -> Vec<u8> {
    let proof = exported(height);
    if height == 1 {
        return proof.block_wire;
    }
    let (original, certificate) = split(&proof.block_wire).unwrap();
    let bytes = certificate.commit_qc();
    let qc: Qc =
        norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))
            .unwrap();
    let old = norito::encode_canonical(&OldCommit {
        kind: qc.kind,
        instance: qc.instance,
        epoch: qc.epoch,
        height: qc.height,
        view: qc.view,
        block_hash: qc.block_hash,
        result: qc.result,
        signers: qc.signers,
        agg_sig: FixedAggregate(
            qc.agg_sig
                .0
                .as_ref()
                .try_into()
                .expect("the old release used a 96-byte BLS signature"),
        ),
    })
    .unwrap();
    assert_ne!(old, bytes);
    norito::encode_canonical_with_prefix(
        &Frame {
            original,
            certificate: Some(CommitCertificate::from_untrusted_parts(
                certificate.consensus_header().to_vec(),
                old,
                certificate.result_preimage().to_vec(),
                certificate.availability().to_vec(),
            )),
        },
        &proof.block_wire[..1],
    )
    .unwrap()
}

fn store(frames: &[Vec<u8>]) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let mut index = Vec::new();
    let mut data = Vec::new();
    for frame in frames {
        index.extend(u64::try_from(data.len()).unwrap().to_le_bytes());
        index.extend(u64::try_from(frame.len()).unwrap().to_le_bytes());
        data.extend(frame);
    }
    std::fs::write(root.path().join(INDEX), index).unwrap();
    std::fs::write(root.path().join(DATA), data).unwrap();
    root
}

#[test]
fn a_block_store_gives_the_same_proofs_as_the_export_tool() {
    let root = store(&[stored(1), stored(2), stored(3)]);
    let archive = Archive::open(root.path(), 3).unwrap();
    assert!(matches!(archive, Archive::Store(_)));
    for height in 1..=3 {
        assert_eq!(archive.proof(height).unwrap(), exported(height));
    }
    assert!(archive.proof(0).is_err());
    assert!(archive.proof(4).is_err());
}

#[test]
fn a_folder_of_exported_proofs_is_read_as_it_stands() {
    let root = tempfile::tempdir().unwrap();
    for (height, bytes) in (1..).zip(FIXTURES) {
        std::fs::write(root.path().join(format!("{height}.norito")), bytes).unwrap();
    }
    let archive = Archive::open(root.path(), 3).unwrap();
    assert!(matches!(archive, Archive::Proofs(_)));
    assert_eq!(archive.proof(2).unwrap(), exported(2));
    std::fs::write(root.path().join("INCOMPLETE"), b"x").unwrap();
    assert!(Archive::open(root.path(), 3).is_err());
}

#[test]
fn a_store_for_another_cut_or_with_a_missing_block_is_refused() {
    let frames = [stored(1), stored(2), stored(3)];
    let root = store(&frames);
    for last in [0, 2, 4] {
        assert!(Archive::open(root.path(), last).is_err());
    }
    // The old node drops old bodies by an index row that points past the data file.
    let index = root.path().join(INDEX);
    let good = std::fs::read(&index).unwrap();
    for (at, value) in [(16, u64::MAX), (24, 0), (24, u64::MAX)] {
        let mut changed = good.clone();
        changed[at..at + 8].copy_from_slice(&value.to_le_bytes());
        std::fs::write(&index, changed).unwrap();
        let archive = Archive::open(root.path(), 3).unwrap();
        assert!(archive.proof(1).is_ok());
        assert!(archive.proof(2).is_err());
    }
    // A frame under another height is not that height's block.
    let swapped = store(&[frames[0].clone(), frames[2].clone(), frames[1].clone()]);
    let archive = Archive::open(swapped.path(), 3).unwrap();
    assert!(archive.proof(2).is_err());
    assert!(archive.proof(3).is_err());
}

#[test]
fn a_changed_certificate_is_refused_or_changes_the_proof() {
    let frame = stored(2);
    assert_eq!(current_proof(&frame, 2).unwrap(), exported(2));
    // The current container is not what the old release stores.
    assert!(current_proof(&exported(2).block_wire, 2).is_err());
    let mut changed = frame.clone();
    *changed.last_mut().unwrap() ^= 1;
    assert!(current_proof(&changed, 2).is_err());
    assert!(current_proof(&frame[..frame.len() - 1], 2).is_err());
    assert!(current_proof(&[], 2).is_err());
}

#[test]
fn a_walk_refuses_a_cut_at_or_below_the_foundation() {
    let root = store(&[stored(1), stored(2), stored(3)]);
    let archive = Archive::open(root.path(), 3).unwrap();
    assert!(walk(&archive, 3, [1; 32], [1; 32]).is_err());
}
