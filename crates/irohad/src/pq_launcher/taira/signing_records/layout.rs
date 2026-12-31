//! `signing-records layout`: the records of one seat between this release and the release
//! before exclusion witnesses, on any network.
//!
//! The conversion itself is `iroha_core::sumeragi::records::before_exclusion`. This command
//! takes the record store from the seat's own configuration and holds both locks of the
//! parent module while it writes, so no node of either release can run meanwhile.

use super::*;
use iroha_config::node_config::{NodeConfigOptions, NodeFile, open_node_config};
use iroha_core::sumeragi::records::{
    NoFaults,
    before_exclusion::{Conversion, Layout, Replaced},
    write_atomic,
};

#[derive(clap::Args)]
pub(super) struct Request {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Check that this release can start with every record of the seat. Writes nothing, and
    /// the former node may run meanwhile.
    Check {
        /// The seat's node configuration.
        #[arg(long)]
        config: PathBuf,
    },
    /// Convert every record of the stopped seat to this release, or none if one is refused.
    Convert {
        /// The seat's node configuration.
        #[arg(long)]
        config: PathBuf,
        /// New file that names every replaced record. It is durable before the first change.
        #[arg(long)]
        receipt: PathBuf,
    },
    /// Reverse one conversion exactly. Refused after a start of this release changed a record.
    Undo {
        /// The seat's node configuration.
        #[arg(long)]
        config: PathBuf,
        /// The receipt of that conversion.
        #[arg(long)]
        receipt: PathBuf,
    },
    /// Give the records of the stopped seat, with everything this release signed, back to the
    /// former release. Refused if one holds an exclusion witness.
    Return {
        /// The seat's node configuration.
        #[arg(long)]
        config: PathBuf,
    },
}

/// The record store and the Kura store that the node of `config` uses.
fn stores(config: PathBuf) -> io::Result<(PathBuf, PathBuf)> {
    // An error could quote a private value of the file.
    let unusable = || refused("the node configuration cannot be used");
    let reader = open_node_config(NodeFile::Path(config), NodeConfigOptions { sora: true })
        .map_err(|_| unusable())?;
    let (user, _) = reader.read().map_err(|_| unusable())?;
    let config = user.parse().map_err(|_| unusable())?;
    Ok((
        config.sumeragi.records_dir,
        config.kura.store_dir.resolve_relative_path(),
    ))
}

fn encode(replaced: &[Replaced]) -> String {
    let mut lines = String::new();
    for Replaced {
        file,
        before,
        after,
    } in replaced
    {
        let _ = writeln!(lines, "{before} {after} {}", file.display());
    }
    lines
}

fn decode(receipt: &str) -> io::Result<Vec<Replaced>> {
    receipt
        .lines()
        .map(|line| {
            let mut parts = line.splitn(3, ' ');
            let mut next = || parts.next().ok_or(());
            let (before, after, file) = (next()?, next()?, next()?);
            Ok(Replaced {
                file: file.into(),
                before: before.parse().map_err(drop)?,
                after: after.parse().map_err(drop)?,
            })
        })
        .collect::<Result<_, ()>>()
        .map_err(|()| refused("this is no receipt of a conversion"))
}

fn convert(records: &Path, receipt: &Path) -> io::Result<Conversion> {
    let conversion = Conversion::check(&BlsCrypto::new(), records, Layout::Current)?;
    let (Some(parent), Some(name)) = (receipt.parent(), receipt.file_name()) else {
        return Err(refused("the receipt needs a file name"));
    };
    if receipt.symlink_metadata().is_ok() {
        return Err(refused("the receipt exists; undo that conversion first"));
    }
    let lines = encode(&conversion.replaced());
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    write_atomic(&NoFaults, parent, &name.to_string_lossy(), lines.as_bytes())?;
    conversion.apply()?;
    Ok(conversion)
}

pub(super) fn run(request: Request) -> io::Result<()> {
    let crypto = BlsCrypto::new();
    let conversion = match request.action {
        Action::Check { config } => {
            let (records, _) = stores(config)?;
            Conversion::check(&crypto, &records, Layout::Current)?
        }
        Action::Convert { config, receipt } => {
            let (records, store) = stores(config)?;
            let _held = hold(&records, &store)?;
            convert(&records, &receipt)?
        }
        Action::Undo { config, receipt } => {
            let (records, store) = stores(config)?;
            let _held = hold(&records, &store)?;
            let replaced = decode(&fs::read_to_string(receipt)?)?;
            let undo = Conversion::undo(&crypto, &records, &replaced)?;
            undo.apply()?;
            undo
        }
        Action::Return { config } => {
            let (records, store) = stores(config)?;
            let _held = hold(&records, &store)?;
            let back = Conversion::check(&crypto, &records, Layout::Former)?;
            back.apply()?;
            back
        }
    };
    println!(
        "{{\"records\":{},\"replaced\":{}}}",
        conversion.records(),
        conversion.replaced().len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_core::sumeragi::records::before_exclusion::exact as before_exclusion;

    /// A record of the former release, see the README beside it.
    const FORMER: &[u8] = include_bytes!(
        "../../../../../iroha_sumeragi/src/safety/before_exclusion/fixtures/bls-idle.record"
    );

    /// A stopped seat with that record in its place.
    fn seat() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let (record, _) = before_exclusion::adopt(&BlsCrypto::new(), FORMER).unwrap();
        let place = dir
            .path()
            .join("records")
            .join(hex::encode(record.instance.0));
        fs::create_dir_all(&place).unwrap();
        let file = place.join(FileRecordStore::record_name(&record.key));
        fs::write(&file, FORMER).unwrap();
        (dir, file)
    }

    #[test]
    fn a_receipt_names_the_conversion_and_undoes_it_exactly() {
        let (dir, file) = seat();
        let records = dir.path().join("records");
        let receipt = dir.path().join("receipt");
        assert_eq!(convert(&records, &receipt).unwrap().replaced().len(), 1);
        assert_ne!(fs::read(&file).unwrap(), FORMER);
        assert!(
            convert(&records, &receipt).is_err(),
            "one receipt, one conversion"
        );

        let replaced = decode(&fs::read_to_string(&receipt).unwrap()).unwrap();
        let undo = Conversion::undo(&BlsCrypto::new(), &records, &replaced).unwrap();
        undo.apply().unwrap();
        assert_eq!(fs::read(&file).unwrap(), FORMER);
    }

    #[test]
    fn a_refused_seat_leaves_no_receipt() {
        let (dir, file) = seat();
        fs::write(file, b"torn").unwrap();
        let receipt = dir.path().join("receipt");
        assert!(convert(&dir.path().join("records"), &receipt).is_err());
        assert!(!receipt.exists());
    }

    #[test]
    fn only_a_receipt_is_read_as_one() {
        assert!(decode("").unwrap().is_empty());
        for text in ["x", "00 00 a/b", "\n"] {
            assert!(decode(text).is_err());
        }
    }
}
