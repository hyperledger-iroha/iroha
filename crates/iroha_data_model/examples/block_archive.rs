//! Compare standalone Norito records with indexed archives of signed wires and dense model frames.
//!
//! Run `cargo run --release -p iroha_data_model --features norito/compression --example
//! block_archive -- fixtures/core/first_release_history`. Each directory argument is a separate
//! chain segment containing contiguous `.wire` files in lexical height order (zero-pad names).
//! The first block may have any height. The benchmark checks each subsequent parent hash.
//! Pass `--rounds 100` before the directories for repeated timing of very small captures.
//! For Kura captures, use `BlockStore::read_block_wire` with each committed index entry's
//! start and wire length to extract the exact signed bytes. Deduplicate replicated captures
//! by block-header hash and place each remaining contiguous segment in its own directory.
//!
//! Byte totals include all encoded headers, dictionaries and indexes. Timings are wall-clock
//! point reads from resident bytes with an open reader, including output allocation. Each read
//! returns either the typed block or the exact signed wire. Open and first-read timings use
//! fresh readers over the same resident bytes and include dictionary setup on demand.
//! The benchmark verifies the original signed wire for every representation before timing reads.

use std::{
    env, fs,
    hint::black_box,
    io::{self, Cursor, Read},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use iroha_data_model::block::{SignedBlock, decode_framed_signed_block};
use norito::wire_archive::{self, WireArchive};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

// Bound the live input per archive so multi-thousand-block captures can be streamed in groups.
const GROUP_RECORDS: usize = 64;
const GROUP_BYTES: usize = 64 * 1024 * 1024;
const DEFAULT_ROUNDS: usize = 5;

#[derive(Default)]
struct Report {
    blocks: usize,
    groups: usize,
    wire_bytes: u64,
    profiles: [Metrics; 3],
}

#[derive(Default)]
struct Metrics {
    bytes: u64,
    open: Vec<Duration>,
    first_wire: Vec<Duration>,
    wire: Vec<Duration>,
    typed: Vec<Duration>,
}

fn sample<T>(samples: &mut Vec<Duration>, read: impl FnOnce() -> Result<T>) -> Result<()> {
    let start = Instant::now();
    let value = black_box(read()?);
    samples.push(start.elapsed());
    drop(value);
    Ok(())
}

// Deterministic Fisher–Yates permutation. Its seed controls only the benchmark access order.
fn shuffle(order: &mut [usize], seed: &mut u64) {
    for i in (1..order.len()).rev() {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let j = ((*seed >> 32) as usize) % (i + 1);
        order.swap(i, j);
    }
}

enum Source<'a> {
    Standalone(&'a [Vec<u8>]),
    Wire(WireArchive<Cursor<&'a [u8]>>),
    Dense(WireArchive<Cursor<&'a [u8]>>),
}

impl Source<'_> {
    fn signed_wire(&mut self, index: usize) -> Result<Vec<u8>> {
        match self {
            Self::Wire(archive) => Ok(archive.read(index, GROUP_BYTES)?),
            _ => Ok(self.typed_block(index)?.encode_wire()?),
        }
    }

    fn typed_block(&mut self, index: usize) -> Result<SignedBlock> {
        Ok(match self {
            Self::Standalone(records) => norito::decode_from_bytes(&records[index])?,
            Self::Wire(archive) => decode_framed_signed_block(&archive.read(index, GROUP_BYTES)?)?,
            Self::Dense(archive) => norito::decode_from_bytes(&archive.read(index, GROUP_BYTES)?)?,
        })
    }
}

fn pack(records: &[Vec<u8>]) -> Result<Vec<u8>> {
    let borrowed: Vec<_> = records.iter().map(Vec::as_slice).collect();
    let mut bytes = Vec::new();
    wire_archive::write(&mut bytes, &borrowed)?;
    Ok(bytes)
}

fn open_archive<'a>(bytes: &'a [u8], index: usize) -> Result<Source<'a>> {
    let archive = WireArchive::open(Cursor::new(bytes))?;
    Ok(if index == 1 {
        Source::Wire(archive)
    } else {
        Source::Dense(archive)
    })
}

fn measure_group(
    wires: &[Vec<u8>],
    standalone: &[Vec<u8>],
    dense: &[Vec<u8>],
    report: &mut Report,
    rounds: usize,
) -> Result<()> {
    let packed = [pack(wires)?, pack(dense)?];
    let mut sources = vec![Source::Standalone(standalone)];
    report.profiles[0].bytes += standalone.iter().map(|w| w.len() as u64).sum::<u64>();
    for (offset, bytes) in packed.iter().enumerate() {
        let index = offset + 1;
        let start = Instant::now();
        sources.push(open_archive(bytes, index)?);
        report.profiles[index].open.push(start.elapsed());
        report.profiles[index].bytes += bytes.len() as u64;
    }
    for (index, wire) in wires.iter().enumerate() {
        for source in &mut sources {
            if source.signed_wire(index)? != *wire
                || source.typed_block(index)?.encode_wire()? != *wire
            {
                return Err(format!("signed wire mismatch at archive record {index}").into());
            }
        }
    }
    let mut order: Vec<_> = (0..wires.len()).collect();
    let mut seed = 19;
    for round in 0..rounds {
        shuffle(&mut order, &mut seed);
        for (offset, bytes) in packed.iter().enumerate() {
            let index = offset + 1;
            sample(&mut report.profiles[index].first_wire, || {
                open_archive(bytes, index)?.signed_wire(order[0])
            })?;
        }
        // Traverse each shuffled sequence separately so adjacent measurements never
        // prime the other indexed path with this same block's dictionary.
        for offset in 0..6 {
            let mode = (round + offset) % 6;
            let source = &mut sources[mode / 2];
            let metrics = &mut report.profiles[mode / 2];
            for &index in &order {
                if mode % 2 == 0 {
                    sample(&mut metrics.wire, || source.signed_wire(index))?;
                } else {
                    sample(&mut metrics.typed, || source.typed_block(index))?;
                }
            }
        }
    }
    report.groups += 1;
    report.blocks += wires.len();
    report.wire_bytes += wires.iter().map(|w| w.len() as u64).sum::<u64>();
    Ok(())
}

fn measure_directory(root: &Path, report: &mut Report, rounds: usize) -> Result<()> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "wire") && entry.file_type()?.is_file() {
            paths.push(path);
        }
    }
    if paths.is_empty() {
        return Err(format!("no .wire files in {}", root.display()).into());
    }
    paths.sort();
    let mut previous = None;
    let mut wires = Vec::new();
    let mut standalone = Vec::new();
    let mut dense = Vec::new();
    let mut group_bytes = 0;
    for path in paths {
        let mut wire = Vec::new();
        fs::File::open(&path)?
            .take(GROUP_BYTES as u64 + 1)
            .read_to_end(&mut wire)?;
        if wire.len() > GROUP_BYTES {
            return Err(format!(
                "{} exceeds the {GROUP_BYTES}-byte record limit",
                path.display()
            )
            .into());
        }
        let block = decode_framed_signed_block(&wire)
            .map_err(|err| format!("{}: {err}", path.display()))?;
        let header = block.header();
        if let Some((height, hash)) = previous
            && (Some(header.height().get()) != u64::checked_add(height, 1)
                || header.prev_block_hash() != Some(hash))
        {
            return Err(format!(
                "{} does not follow height {height} of this chain",
                path.display()
            )
            .into());
        }
        previous = Some((header.height().get(), header.hash()));
        if wires.len() == GROUP_RECORDS || group_bytes + wire.len() > GROUP_BYTES {
            measure_group(&wires, &standalone, &dense, report, rounds)?;
            wires.clear();
            standalone.clear();
            dense.clear();
            group_bytes = 0;
        }
        group_bytes += wire.len();
        standalone.push(norito::to_storage_bytes(&block)?);
        dense.push(norito::encode_canonical_with_layout(
            &block,
            norito::core::WireLayout::Dense,
        )?);
        wires.push(wire);
    }
    measure_group(&wires, &standalone, &dense, report, rounds)
}

fn percentiles(samples: &mut [Duration]) -> (Duration, Duration) {
    samples.sort_unstable();
    let rank = |percent: usize| (samples.len() * percent).div_ceil(100_usize) - 1;
    (samples[rank(50)], samples[rank(95)])
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1).peekable();
    let rounds = if args.peek().is_some_and(|arg| arg == "--rounds") {
        args.next();
        args.next()
            .and_then(|value| value.to_str()?.parse::<std::num::NonZeroUsize>().ok())
            .ok_or("--rounds needs a positive integer")?
            .get()
    } else {
        DEFAULT_ROUNDS
    };
    let directories: Vec<PathBuf> = args.map(PathBuf::from).collect();
    if directories.is_empty() {
        return Err(io::Error::other(
            "usage: block_archive [--rounds N] <wire-directory> [wire-directory ...]",
        )
        .into());
    }
    let mut report = Report::default();
    for directory in &directories {
        measure_directory(directory, &mut report, rounds)?;
    }
    println!(
        "{} blocks in {} groups across {} chain segments",
        report.blocks,
        report.groups,
        directories.len()
    );
    println!("canonical wire bytes = {}", report.wire_bytes);
    for (name, metrics) in ["standalone", "indexed wire", "indexed dense"]
        .into_iter()
        .zip(&mut report.profiles)
    {
        println!("{name} bytes = {}", metrics.bytes);
        for (operation, samples) in [
            ("open", &mut metrics.open),
            ("open and first signed wire", &mut metrics.first_wire),
            ("signed wire", &mut metrics.wire),
            ("typed block", &mut metrics.typed),
        ] {
            if !samples.is_empty() {
                let (p50, p95) = percentiles(samples);
                println!(
                    "{name} {operation}: {} samples, p50 {p50:?}, p95 {p95:?}",
                    samples.len()
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shuffles_are_permutations_and_percentiles_use_observed_samples() {
        let mut order: Vec<_> = (0..64).collect();
        shuffle(&mut order, &mut 19);
        assert!(!order.is_sorted());
        let mut samples: Vec<_> = order
            .iter()
            .map(|&i| Duration::from_nanos(i as u64 + 1))
            .collect();
        assert_eq!(
            percentiles(&mut samples),
            (Duration::from_nanos(32), Duration::from_nanos(61))
        );
        order.sort_unstable();
        assert_eq!(order, (0..64).collect::<Vec<_>>());
    }

    #[test]
    fn verifies_historical_records_and_rejects_gaps() {
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/core/first_release_history");
        let mut report = Report::default();
        measure_directory(&source, &mut report, DEFAULT_ROUNDS).unwrap();
        assert_eq!((report.blocks, report.groups), (3, 1));
        let [standalone, wire, dense] = &report.profiles;
        assert!(wire.bytes * 100 < standalone.bytes * 85);
        assert!(dense.bytes * 100 < standalone.bytes * 80);
        for metrics in report.profiles {
            assert_eq!(metrics.wire.len(), 3 * DEFAULT_ROUNDS);
        }
        let dir = tempfile::tempdir().unwrap();
        for height in [1, 3] {
            let name = format!("block-{height}.wire");
            fs::copy(source.join(&name), dir.path().join(name)).unwrap();
        }
        assert!(
            measure_directory(dir.path(), &mut Report::default(), DEFAULT_ROUNDS)
                .unwrap_err()
                .to_string()
                .contains("does not follow")
        );
    }
}
