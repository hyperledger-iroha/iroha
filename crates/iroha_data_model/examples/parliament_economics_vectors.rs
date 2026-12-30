//! Reproduce the synthetic SORA Parliament economic frames for SDK tests.
use std::{fs, io, path::Path};

fn main() -> io::Result<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/governance");
    let vectors = iroha_data_model::governance::economics::funded_vectors()
        .map_err(|e| io::Error::other(format!("invalid economic vectors {e:?}")))?;
    for (name, bytes) in vectors {
        fs::write(dir.join(name), bytes)?;
    }
    Ok(())
}
