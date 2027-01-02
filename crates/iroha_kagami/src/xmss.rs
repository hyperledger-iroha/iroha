//! Local-only key creation before the final genesis signature.
use std::{
    io::{BufWriter, Write},
    path::PathBuf,
};

use crate::{Outcome, RunArgs};
use iroha_core::sumeragi::finality::xmss::ValidatorV1;
use iroha_crypto::PublicKey;

#[derive(clap::Subcommand)]
pub enum Command {
    /// Generate fresh private custody and print one public genesis row.
    Enroll {
        /// Absolute, new private directory owned by this validator.
        #[arg(long)]
        issuer_dir: PathBuf,
        /// Exact ML-DSA-65 public key of the validator.
        #[arg(long)]
        validator_public_key: String,
        /// Last covered block is 2^(depth - 1).
        #[arg(long, value_parser = clap::value_parser!(u32).range(2..=32))]
        tree_depth: u32,
    },
}

impl<T: Write> RunArgs<T> for Command {
    fn run(self, writer: &mut BufWriter<T>) -> Outcome {
        let Self::Enroll {
            issuer_dir,
            validator_public_key,
            tree_depth,
        } = self;
        let key: PublicKey = validator_public_key.parse()?;
        if !issuer_dir.is_absolute() || key.try_to_multihash_string()? != validator_public_key {
            color_eyre::eyre::bail!("expected absolute issuer path and canonical validator key");
        }
        let public = ValidatorV1::enroll(&issuer_dir, &key, tree_depth)?;
        // Ordered fields match the strict canonical JSON accepted by genesis sign.
        let row = std::collections::BTreeMap::from([
            ("validator", validator_public_key),
            ("xmss_key_hex", hex::encode(public)),
        ]);
        writeln!(writer, "{}", norito::json::to_json(&row)?)?;
        writer.flush()?;
        Ok(())
    }
}
