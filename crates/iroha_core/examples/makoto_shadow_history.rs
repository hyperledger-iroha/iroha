//! Publish the pinned four-validator history into a fresh offline Kura store.
//! Each newline on stdin permits one more append so the shadow can follow live publication.

use std::{
    error::Error,
    fs,
    io::{self, BufRead, Write},
    path::Path,
};

use iroha_core::kura::BlockStore;
use iroha_data_model::block::decode_framed_signed_block;

const HISTORY: [&[u8]; 3] = [
    include_bytes!("../../../fixtures/core/first_release_history/block-1.wire"),
    include_bytes!("../../../fixtures/core/first_release_history/block-2.wire"),
    include_bytes!("../../../fixtures/core/first_release_history/block-3.wire"),
];

fn publish(path: &Path, input: impl BufRead, mut output: impl Write) -> Result<(), Box<dyn Error>> {
    // This example may only construct a new disposable store.
    fs::create_dir(path)?;
    let mut store = BlockStore::new(path);
    store.create_files_if_they_do_not_exist()?;
    for (index, (command, wire)) in input.lines().take(HISTORY.len()).zip(HISTORY).enumerate() {
        if !command?.is_empty() {
            return Err("expected an empty line to publish the next block".into());
        }
        let block = decode_framed_signed_block(wire)?;
        if block.encode_wire()?.as_slice() != wire
            || block.header().height().get() != index as u64 + 1
        {
            return Err("pinned history failed canonical roundtrip or height check".into());
        }
        store.append_block_to_chain(&block)?;
        writeln!(output, "{}", index + 1)?;
        output.flush()?;
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let path = args
        .next()
        .ok_or("supply a new directory for the test store")?;
    if args.next().is_some() {
        return Err("expected exactly one directory".into());
    }
    publish(Path::new(&path), io::stdin().lock(), io::stdout().lock())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finishes_after_last_publication_without_reading_a_fourth_command() {
        let dir = tempfile::tempdir().expect("temporary parent");
        let mut input = &b"\n\n\nunused\n"[..];
        let mut output = Vec::new();
        publish(&dir.path().join("blocks"), &mut input, &mut output).expect("full history");
        assert_eq!(output, b"1\n2\n3\n");
        assert_eq!(input, b"unused\n");
    }

    #[test]
    fn publishes_only_requested_prefix_and_refuses_existing_store() {
        let dir = tempfile::tempdir().expect("temporary parent");
        let store = dir.path().join("blocks");
        let mut output = Vec::new();
        publish(&store, &b"\n\n"[..], &mut output).expect("two appends");
        assert_eq!(output, b"1\n2\n");
        assert_eq!(
            fs::read(store.join("blocks.index")).expect("index").len(),
            32
        );
        assert!(store.join("blocks.count.norito").is_file());
        assert!(publish(&store, &b"\n"[..], io::sink()).is_err());
    }
}
