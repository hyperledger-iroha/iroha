//! Proof transport checks only. No fixture grants finality.

use super::*;

fn commit() -> PredecessorCommit {
    PredecessorCommit {
        kind: VoteKind::Commit,
        instance: Hash32([1; 32]),
        epoch: EpochId {
            epoch: 4,
            context: Hash32([7; 32]),
        },
        height: 15_010,
        view: 9,
        block_hash: Hash32([3; 32]),
        result: Hash32([5; 32]),
        signers: Bitmap::from_bytes(vec![0b1011]),
        agg_sig: FixedAggregate([17; 96]),
    }
}

#[test]
fn only_the_signature_container_changes() {
    let old = commit();
    let bytes = norito::encode_canonical(&old).unwrap();
    let current = convert_qc(&bytes, old.height, old.result).unwrap();
    let qc: Qc = norito::decode_canonical_with_limits(
        &current,
        norito::canonical_decode_limits(current.len()),
    )
    .unwrap();
    assert_eq!(
        qc,
        Qc {
            kind: old.kind,
            instance: old.instance,
            epoch: old.epoch,
            height: old.height,
            view: old.view,
            block_hash: old.block_hash,
            result: old.result,
            signers: old.signers,
            agg_sig: AggregateSignature(old.agg_sig.0),
        }
    );
    assert!(convert_qc(&current, old.height, old.result).is_err());
}

#[test]
fn foreign_result_height_phase_or_malformed_extent_is_rejected() {
    let mut old = commit();
    let mut bytes = norito::encode_canonical(&old).unwrap();
    assert!(convert_qc(&bytes, old.height + 1, old.result).is_err());
    assert!(convert_qc(&bytes, old.height, old.block_hash).is_err());
    bytes.pop();
    assert!(convert_qc(&bytes, old.height, old.result).is_err());
    old.kind = VoteKind::Prepare;
    assert!(
        convert_qc(
            &norito::encode_canonical(&old).unwrap(),
            old.height,
            old.result
        )
        .is_err()
    );
    assert!(field(&[0xff; 10]).is_err());
    assert!(split(&[]).is_err());
    assert!(convert(&[0; 64], 2).is_err());
}

#[test]
fn opaque_prefix_is_retained_and_extra_fields_are_refused() {
    let mut prefix = Vec::new();
    for bytes in [&[1, 2, 3][..], &[4; 256], &[7, 8]] {
        codec::write_len_to_vec_with_flags(
            &mut prefix,
            bytes.len() as u64,
            codec::default_encode_flags(),
        );
        prefix.extend_from_slice(bytes);
    }
    let cert = CommitCertificate::from_untrusted_parts(vec![3], vec![4], vec![5], vec![6]);
    let frame = project(&[1], &prefix, Some(cert.clone())).unwrap();
    let (original, observed) = split(&frame).unwrap();
    assert_eq!(original, prefix);
    assert_eq!(observed, cert);
    let mut corrupt = frame.clone();
    corrupt[1 + codec::Header::SIZE + 1] ^= 1;
    assert!(split(&corrupt).is_err());
    assert!(split(&frame[..frame.len() - 1]).is_err());
    prefix.extend_from_slice(&[1, 0]);
    assert!(split(&project(&[1], &prefix, Some(cert)).unwrap()).is_err());
}

#[test]
fn fresh_export_never_overwrites_or_uses_a_source_directory() {
    let root = std::env::temp_dir().join(format!("taira-proof-export-test-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let source = root.join("input");
    fs::create_dir(&source).unwrap();
    let ranges = [Range {
        source: source.clone(),
        first: 2,
        last: 3,
    }];
    assert!(export(&source, &ranges).is_err());
    assert!(export(&source.join("nested"), &ranges).is_err());
    let output = root.join("out");
    assert!(export(&output, &ranges).is_err()); // H2 missing
    assert!(output.join("INCOMPLETE").is_file());
    let preserved = output.join("2.norito");
    write_new(&preserved, &[1, 2, 3]).unwrap();
    assert!(write_new(&preserved, &[9]).is_err());
    assert!(export(&output, &ranges).is_err());
    assert_eq!(fs::read(&preserved).unwrap(), [1, 2, 3]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for path in [&output, &preserved] {
            assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o077, 0);
        }
    }
    fs::remove_dir_all(root).unwrap();
}
