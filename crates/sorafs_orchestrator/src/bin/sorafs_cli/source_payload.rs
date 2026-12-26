//! Streaming acquisition of an unprepared publication payload.
//!
//! Every command reads its source file or directory in bounded passes. The payload is never held
//! in memory, and a source that changes between passes is refused. Sources above 4 GiB, links and
//! sources that other users can modify are refused before any output is written.

use super::*;
use sorafs_car::{
    CarWriteStats,
    payload_verifier::{
        PayloadVerification, por_commitment, verify_car_reader, verify_payload_reader,
    },
    streaming_input::SourceCarInput,
};
use std::io::Seek as _;

/// Plan a source file or directory under one chunk profile.
pub(super) fn open(path: &Path, profile: ChunkProfile) -> Result<SourceCarInput, String> {
    SourceCarInput::open(path, profile)
        .map_err(|error| format!("failed to plan payload `{}`: {error}", path.display()))
}

/// Plan a source under the manifest's profile and reproduce every manifest commitment.
pub(super) fn open_for_manifest(
    path: &Path,
    manifest: &ManifestV1,
) -> Result<SourceCarInput, String> {
    let mut input = open(path, chunk_profile_from_manifest(manifest)?)?;
    verify(manifest, &mut input)?;
    Ok(input)
}

/// Reproduce every manifest commitment from the planned source.
pub(super) fn verify(manifest: &ManifestV1, input: &mut SourceCarInput) -> Result<(), String> {
    verify_payload_reader(manifest, &input.plan, &mut input.payload)
        .map(|_| ())
        .map_err(|error| format!("payload does not match the canonical manifest: {error}"))
}

/// Derive the PoR root and leave the payload at byte zero.
pub(super) fn por_root(input: &mut SourceCarInput) -> Result<[u8; 32], String> {
    let (root, _) = por_commitment(&input.plan, &mut input.payload)
        .map_err(|error| format!("failed to derive payload PoR root: {error}"))?;
    rewind(input)?;
    Ok(root)
}

fn rewind(input: &mut SourceCarInput) -> Result<(), String> {
    input
        .payload
        .rewind()
        .map_err(|error| format!("failed to rewind payload: {error}"))
}

/// Write the canonical CAR archive and leave the payload at byte zero.
pub(super) fn write_car(
    input: &mut SourceCarInput,
    car_path: &Path,
) -> Result<CarWriteStats, String> {
    let mut writer = BufWriter::new(open_output_file(car_path)?);
    let stats = CarStreamingWriter::new(&input.plan)
        .write_from_reader(&mut input.payload, &mut writer)
        .map_err(format_car_error)?;
    writer
        .flush()
        .map_err(|error| format!("failed to flush `{}`: {error}", car_path.display()))?;
    rewind(input)?;
    Ok(stats)
}

/// Compare a supplied CAR archive with the canonical archive of a planned source.
pub(super) fn verify_car(
    manifest: &ManifestV1,
    input: &mut SourceCarInput,
    car_path: &Path,
) -> Result<PayloadVerification, String> {
    let failure = |error: io::Error| {
        format!(
            "failed to verify CAR archive `{}`: {error}",
            car_path.display()
        )
    };
    let mut car = iroha_fs::RetainedFile::open_regular(car_path).map_err(failure)?;
    let before = car.snapshot().map_err(failure)?;
    if before.local_parts().2 != manifest.car_size {
        return Err("CAR archive length does not match the canonical manifest".to_owned());
    }
    let verification = verify_car_reader(manifest, &input.plan, &mut input.payload, car.file_mut())
        .map_err(|error| format!("failed to verify CAR archive: {error}"))?;
    if car.snapshot().map_err(failure)? != before {
        return Err("CAR archive changed during verification".to_owned());
    }
    Ok(verification)
}

/// Copy the verified payload to one flat file, checking the bytes actually written.
pub(super) fn write_payload(input: &mut SourceCarInput, path: &Path) -> Result<(), String> {
    rewind(input)?;
    let mut writer = BufWriter::new(open_output_file(path)?);
    let mut digest = blake3::Hasher::new();
    let mut buffer = [0_u8; 64 * 1024];
    let mut written = 0_u64;
    loop {
        let count = input
            .payload
            .read(&mut buffer)
            .map_err(|error| format!("failed to read payload: {error}"))?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
        writer
            .write_all(&buffer[..count])
            .map_err(|error| format!("failed to write `{}`: {error}", path.display()))?;
        written += count as u64;
    }
    writer
        .flush()
        .map_err(|error| format!("failed to flush `{}`: {error}", path.display()))?;
    if written != input.plan.content_length || digest.finalize() != input.plan.payload_digest {
        return Err("payload changed while it was being written".to_owned());
    }
    Ok(())
}

/// Describe the planned source for a pack summary.
pub(super) fn summary(path: &Path, input: &SourceCarInput) -> InputSummary {
    if input.is_directory {
        InputSummary::Directory {
            path: path.to_path_buf(),
            file_count: input.plan.files.len() as u64,
        }
    } else {
        InputSummary::File {
            path: path.to_path_buf(),
            bytes: input.plan.content_length,
        }
    }
}

/// Published name of the source's shape.
pub(super) fn kind(input: &SourceCarInput) -> &'static str {
    if input.is_directory {
        "directory"
    } else {
        "file"
    }
}

/// Ordered path/size table of a directory source; a raw file has none.
pub(super) fn storage_files(input: &SourceCarInput) -> Option<Vec<StorageFileEntryOwned>> {
    input.is_directory.then(|| {
        input
            .plan
            .files
            .iter()
            .map(|file| StorageFileEntryOwned {
                path: file.path.clone(),
                size: file.size,
            })
            .collect()
    })
}

/// Expected gateway responses from the digests of the planned bytes.
pub(super) fn gateway_expectations(input: &SourceCarInput) -> Vec<GatewayExpectation> {
    let mut expectations = Vec::new();
    for (file, digest) in input.plan.files.iter().zip(&input.file_digests) {
        let expected = GatewayExpectation {
            path: input.is_directory.then(|| file.path.clone()),
            bytes: file.size,
            blake3_hex: hex_encode(digest),
        };
        if input.is_directory && file.path.as_slice() == ["index.html"] {
            expectations.insert(
                0,
                GatewayExpectation {
                    path: None,
                    ..expected.clone()
                },
            );
        }
        expectations.push(expected);
    }
    expectations
}

#[cfg(test)]
#[path = "source_payload/tests.rs"]
mod tests;
