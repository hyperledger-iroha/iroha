//! Bounded acquisition of an unprepared file or directory for canonical CAR publication.
//!
//! One streaming pass derives the same plan as the eager planner without retaining payload bytes.
//! Every later pass reads the original source again and refuses files or directories that changed
//! after acquisition, so the source must stay unchanged until publication finishes.

use super::{MAX_STREAMING_INPUT_BYTES, NativePayloadReader};
use crate::{
    CAR_DIRECTORY_MAX_ENTRIES, CAR_PLAN_MAX_CHUNKS, CarBuildPlan, CarChunk, DirectoryPayload,
    FilePlan, PayloadSource as _, ensure_car_plan_profile, ensure_plan_file_count, validate_path,
};
use iroha_fs::{FileSnapshot, ReaderDirectory, RetainedFile};
use sorafs_chunker::{ChunkProfile, Chunker};
use std::{
    fs,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

/// Maximum reusable acquisition buffer. Chunk boundaries are independent of read size.
const READ_BUFFER_BYTES: usize = 1024 * 1024;

/// A native source, its canonical plan and its per-file digests.
pub struct SourceCarInput {
    /// Canonical path and chunk inventory, equal to the eager planner's.
    pub plan: CarBuildPlan,
    /// Seekable payload that refuses a changed source on every pass.
    pub payload: SourcePayloadReader,
    /// BLAKE3 file digests in the order of `plan.files`.
    pub file_digests: Vec<[u8; 32]>,
    /// Whether the source is a directory rather than one raw file.
    pub is_directory: bool,
}

impl SourceCarInput {
    /// Plan a regular file or directory tree with a fixed read buffer.
    ///
    /// The native filesystem custody policy applies to the source and its ancestors: links,
    /// foreign ownership and foreign write access are refused. Nonportable paths, payloads above
    /// [`MAX_STREAMING_INPUT_BYTES`] and plans outside the fixed plan and ingest bounds are refused
    /// before chunking where the inventory establishes them.
    ///
    /// # Errors
    /// Refuses an invalid profile, unsafe, unsupported, empty, oversized or changing sources, and
    /// native I/O errors.
    pub fn open(path: &Path, profile: ChunkProfile) -> io::Result<Self> {
        ensure_car_plan_profile(profile).map_err(invalid)?;
        let path = resolve(path)?;
        let metadata = fs::symlink_metadata(&path)?;
        let is_directory = metadata.is_dir();
        let (files, mut payload) = if is_directory {
            open_directory(&path)?
        } else if metadata.is_file() {
            open_file(&path)?
        } else {
            return Err(invalid("source must be a regular file or directory"));
        };
        payload.revalidate()?;
        let (plan, file_digests) = plan_files::<true>(profile, files, &mut payload)?;
        payload.revalidate()?;
        payload.rewind()?;
        plan.validate_for_ingest().map_err(invalid)?;
        Ok(Self {
            plan,
            payload,
            file_digests,
            is_directory,
        })
    }
}

impl CarBuildPlan {
    /// Derive the canonical plan in one pass over the concatenated bytes of the ordered files.
    ///
    /// The inventory supplies only paths and sizes. Chunk ranges are recomputed independently
    /// for each file, including empty files. A single unnamed file represents a raw payload.
    /// Reads exactly the declared length and probes one more byte to verify EOF.
    ///
    /// # Errors
    /// Rejects invalid profiles, noncanonical paths, inventories outside the streaming or plan
    /// limits, short or trailing payloads, and reader errors.
    pub fn from_payload_reader(
        profile: ChunkProfile,
        files: Vec<FilePlan>,
        reader: &mut impl Read,
    ) -> io::Result<Self> {
        ensure_car_plan_profile(profile).map_err(invalid)?;
        ensure_plan_file_count(files.len()).map_err(invalid)?;
        if files.is_empty() {
            return Err(invalid("source inventory contains no files"));
        }
        let mut length = 0_u64;
        let mut previous: Option<&[String]> = None;
        for file in &files {
            if files.len() != 1 || !file.path.is_empty() {
                validate_path(&file.path).map_err(invalid)?;
            }
            if previous
                .is_some_and(|path| path >= file.path.as_slice() || file.path.starts_with(path))
            {
                return Err(invalid(
                    "source paths must be strictly ordered without file/directory conflicts",
                ));
            }
            previous = Some(&file.path);
            length = length
                .checked_add(file.size)
                .filter(|length| *length <= MAX_STREAMING_INPUT_BYTES)
                .ok_or_else(|| invalid("source payload exceeds the 4 GiB limit"))?;
        }
        let (plan, _) = plan_files::<false>(profile, files, reader)?;
        if io::copy(&mut reader.take(1), &mut io::sink())? != 0 {
            return Err(invalid("source payload contains trailing bytes"));
        }
        plan.validate().map_err(invalid)?;
        Ok(plan)
    }
}

/// Bounded seekable view of an acquired source, never a whole-payload allocation.
pub struct SourcePayloadReader(SourcePayload);

enum SourcePayload {
    File(NativePayloadReader),
    Directory(DirectoryReader),
}

impl SourcePayloadReader {
    /// Recheck the complete source inventory, including empty files and directory membership.
    ///
    /// # Errors
    /// Refuses changed, replaced, added or removed entries, changed custody and native I/O errors.
    pub fn revalidate(&mut self) -> io::Result<()> {
        match &mut self.0 {
            SourcePayload::File(reader) => reader.revalidate(),
            SourcePayload::Directory(reader) => reader.revalidate(),
        }
    }
}

impl Read for SourcePayloadReader {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        match &mut self.0 {
            SourcePayload::File(reader) => reader.read(bytes),
            SourcePayload::Directory(reader) => reader.read(bytes),
        }
    }
}

impl Seek for SourcePayloadReader {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        match &mut self.0 {
            SourcePayload::File(reader) => reader.seek(from),
            SourcePayload::Directory(reader) => reader.seek(from),
        }
    }
}

/// A directory recorded by snapshot instead of by a retained descriptor, so a large tree does not
/// hold one open file per directory.
struct RecordedDirectory {
    path: PathBuf,
    snapshot: FileSnapshot,
}

struct DirectoryReader {
    payload: DirectoryPayload,
    directories: Vec<RecordedDirectory>,
    length: u64,
    position: u64,
}

impl DirectoryReader {
    fn revalidate(&mut self) -> io::Result<()> {
        for directory in &self.directories {
            if ReaderDirectory::open(&directory.path)?.snapshot()? != directory.snapshot {
                return Err(invalid("source directory changed after acquisition"));
            }
        }
        // Reopens every recorded file and compares its exact snapshot and length.
        self.payload
            .ensure_exhausted(self.length)
            .map_err(io::Error::other)
    }
}

impl Read for DirectoryReader {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let count = usize::try_from((self.length - self.position).min(bytes.len() as u64))
            .map_err(io::Error::other)?;
        if count == 0 {
            self.revalidate()?;
            return Ok(0);
        }
        self.payload
            .read_exact_in_pass(self.position, &mut bytes[..count])
            .map_err(io::Error::other)?;
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for DirectoryReader {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let next = match from {
            SeekFrom::Start(offset) => i128::from(offset),
            SeekFrom::Current(offset) => i128::from(self.position) + i128::from(offset),
            SeekFrom::End(offset) => i128::from(self.length) + i128::from(offset),
        };
        if !(0..=i128::from(self.length)).contains(&next) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "source payload seek outside exact input",
            ));
        }
        self.position = next as u64;
        Ok(self.position)
    }
}

fn invalid(error: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

/// Resolve the parent, leaving the final component unfollowed so a linked source is refused.
fn resolve(path: &Path) -> io::Result<PathBuf> {
    let Some(name) = path.file_name() else {
        return path.canonicalize();
    };
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    Ok(parent.canonicalize()?.join(name))
}

fn open_file(path: &Path) -> io::Result<(Vec<FilePlan>, SourcePayloadReader)> {
    let file = RetainedFile::open_regular(path)?;
    let snapshot = file.snapshot()?;
    let length = snapshot.local_parts().2;
    if length == 0 || length > MAX_STREAMING_INPUT_BYTES {
        return Err(invalid("source file must be nonempty and at most 4 GiB"));
    }
    let files = vec![FilePlan {
        path: Vec::new(),
        first_chunk: 0,
        chunk_count: 0,
        size: length,
    }];
    let reader = NativePayloadReader {
        file,
        snapshot,
        length,
        position: 0,
    };
    Ok((files, SourcePayloadReader(SourcePayload::File(reader))))
}

fn open_directory(path: &Path) -> io::Result<(Vec<FilePlan>, SourcePayloadReader)> {
    let mut inventory = Inventory::default();
    inventory.scan(&ReaderDirectory::open(path)?, &mut Vec::new())?;
    let Inventory {
        mut files,
        directories,
        length,
        ..
    } = inventory;
    if files.is_empty() {
        return Err(invalid("source directory contains no files"));
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    let reader = DirectoryReader {
        payload: DirectoryPayload::new(path, &files)?,
        directories,
        length,
        position: 0,
    };
    Ok((files, SourcePayloadReader(SourcePayload::Directory(reader))))
}

/// Bounded directory inventory; file contents are not read here.
#[derive(Default)]
struct Inventory {
    files: Vec<FilePlan>,
    directories: Vec<RecordedDirectory>,
    entries: usize,
    length: u64,
}

impl Inventory {
    fn scan(&mut self, directory: &ReaderDirectory, logical: &mut Vec<String>) -> io::Result<()> {
        let snapshot = directory.snapshot()?;
        let mut names = Vec::new();
        for entry in fs::read_dir(directory.path())? {
            self.entries = self
                .entries
                .checked_add(1)
                .filter(|entries| *entries <= CAR_DIRECTORY_MAX_ENTRIES)
                .ok_or_else(|| invalid("source directory contains too many entries"))?;
            names.push(
                entry?
                    .file_name()
                    .into_string()
                    .map_err(|_| invalid("source path is not UTF-8"))?,
            );
        }
        names.sort_unstable();
        for name in names {
            logical.push(name.clone());
            // The portable component, depth and length limits bound this recursion.
            validate_path(logical).map_err(invalid)?;
            let metadata = fs::symlink_metadata(directory.path().join(&name))?;
            if metadata.is_dir() {
                self.scan(&directory.open_child(&name)?, logical)?;
            } else if metadata.is_file() {
                self.record(directory, &name, logical)?;
            } else {
                return Err(invalid(
                    "source directories may contain only regular files and directories",
                ));
            }
            logical.pop();
        }
        directory.revalidate()?;
        if directory.snapshot()? != snapshot {
            return Err(invalid("source directory changed during inventory"));
        }
        self.directories.push(RecordedDirectory {
            path: directory.path().to_path_buf(),
            snapshot,
        });
        Ok(())
    }

    fn record(
        &mut self,
        directory: &ReaderDirectory,
        name: &str,
        logical: &[String],
    ) -> io::Result<()> {
        ensure_plan_file_count(self.files.len().saturating_add(1)).map_err(invalid)?;
        let file = directory.open_retained_regular(name)?;
        let size = file.snapshot()?.local_parts().2;
        self.length = self
            .length
            .checked_add(size)
            .filter(|length| *length <= MAX_STREAMING_INPUT_BYTES)
            .ok_or_else(|| invalid("source payload exceeds the 4 GiB limit"))?;
        self.files.push(FilePlan {
            path: logical.to_vec(),
            first_chunk: 0,
            chunk_count: 0,
            size,
        });
        Ok(())
    }
}

/// Chunk every file independently, exactly as the eager planner does, in one bounded pass.
fn plan_files<const FILE_DIGESTS: bool>(
    profile: ChunkProfile,
    mut files: Vec<FilePlan>,
    payload: &mut impl Read,
) -> io::Result<(CarBuildPlan, Vec<[u8; 32]>)> {
    let maximum_chunks = files.iter().try_fold(0_usize, |total, file| {
        let size = usize::try_from(file.size).map_err(invalid)?;
        total
            .checked_add(size.div_ceil(profile.min_size))
            .filter(|total| *total <= CAR_PLAN_MAX_CHUNKS)
            .ok_or_else(|| invalid("source payload has too many chunks"))
    })?;
    let mut chunks = Vec::new();
    chunks.try_reserve_exact(maximum_chunks).map_err(invalid)?;
    let mut file_digests = Vec::new();
    if FILE_DIGESTS {
        file_digests
            .try_reserve_exact(files.len())
            .map_err(invalid)?;
    }
    let largest_file = files.iter().map(|file| file.size).max().unwrap_or(0);
    let mut buffer = vec![0_u8; largest_file.min(READ_BUFFER_BYTES as u64) as usize];
    let mut payload_digest = blake3::Hasher::new();
    let mut base = 0_u64;
    for file in &mut files {
        file.first_chunk = chunks.len();
        if let Some(digest) = chunk_file::<FILE_DIGESTS>(
            profile,
            payload,
            base,
            file.size,
            &mut payload_digest,
            &mut chunks,
            &mut buffer,
        )? {
            file_digests.push(digest);
        }
        file.chunk_count = chunks.len() - file.first_chunk;
        base = base
            .checked_add(file.size)
            .ok_or_else(|| invalid("source payload length overflow"))?;
    }
    Ok((
        CarBuildPlan {
            chunk_profile: profile,
            payload_digest: payload_digest.finalize(),
            content_length: base,
            chunks,
            files,
        },
        file_digests,
    ))
}

/// Append one file's chunks and compute the extra file digest only for native source acquisition.
fn chunk_file<const FILE_DIGESTS: bool>(
    profile: ChunkProfile,
    payload: &mut impl Read,
    base: u64,
    size: u64,
    payload_digest: &mut blake3::Hasher,
    chunks: &mut Vec<CarChunk>,
    buffer: &mut [u8],
) -> io::Result<Option<[u8; 32]>> {
    let mut chunker = Chunker::try_with_profile(profile).map_err(invalid)?;
    let mut file_digest = FILE_DIGESTS.then(blake3::Hasher::new);
    let mut chunk_digest = blake3::Hasher::new();
    let mut consumed = 0_u64;
    let mut boundaries = Vec::new();
    while consumed < size {
        let count = usize::try_from((size - consumed).min(buffer.len() as u64)).map_err(invalid)?;
        let bytes = &mut buffer[..count];
        payload.read_exact(bytes)?;
        payload_digest.update(bytes);
        if let Some(digest) = &mut file_digest {
            digest.update(bytes);
        }
        boundaries.clear();
        chunker.feed(bytes, |boundary| boundaries.push(boundary));
        let mut cursor = 0_usize;
        for boundary in &boundaries {
            // Chunker offsets count from the file start; hash only this buffer's part.
            let end = boundary
                .checked_end()
                .and_then(|end| (end as u64).checked_sub(consumed))
                .and_then(|end| usize::try_from(end).ok())
                .filter(|end| (cursor..=count).contains(end))
                .ok_or_else(|| invalid("source chunk boundary outside the read buffer"))?;
            chunk_digest.update(&bytes[cursor..end]);
            push_chunk(chunks, base, boundary, &chunk_digest)?;
            chunk_digest.reset();
            cursor = end;
        }
        chunk_digest.update(&bytes[cursor..]);
        consumed += count as u64;
    }
    boundaries.clear();
    chunker.finish(|boundary| boundaries.push(boundary));
    // An empty file reports one empty boundary; a plan never contains an empty chunk.
    for boundary in boundaries.iter().filter(|boundary| boundary.length != 0) {
        push_chunk(chunks, base, boundary, &chunk_digest)?;
    }
    Ok(file_digest.map(|digest| digest.finalize().into()))
}

fn push_chunk(
    chunks: &mut Vec<CarChunk>,
    base: u64,
    boundary: &sorafs_chunker::Chunk,
    digest: &blake3::Hasher,
) -> io::Result<()> {
    chunks.push(CarChunk {
        offset: base
            .checked_add(u64::try_from(boundary.offset).map_err(invalid)?)
            .ok_or_else(|| invalid("source chunk offset overflow"))?,
        length: u32::try_from(boundary.length).map_err(invalid)?,
        digest: digest.finalize().into(),
    });
    Ok(())
}

#[cfg(test)]
mod tests;
