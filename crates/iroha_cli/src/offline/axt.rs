//! Offline AXT issuing: prove one exported source call, then sign its spends.
//!
//! `iroha3d --check-replay --axt-issuance-request` writes the first file. Each later step pins
//! the SHA-256 that the step before it printed, checks everything again and writes one new
//! file. Proving needs no key, so it can run on a fast machine without one. Signing needs only
//! the issuer key file and no network. Neither command submits a transaction.
//!
//! These commands do not authenticate the finality of the source call. The exporting node did,
//! and the pinned digest carries that result. Redemption checks the certificate, the proof, the
//! signatures, the handle counter, the budget and the expiry again.

use super::registration::digest;
use crate::{Run, RunContext, cli_output::print_with_optional_text};
use clap::{Args, Subcommand};
use eyre::{Result, WrapErr as _, bail, ensure, eyre};
use iroha_core::fastpq::{
    AxtIssuanceBundleV1, AxtIssuanceTermsV1, AxtUnsignedIssuanceV1,
    MAX_AXT_ISSUANCE_FRAME_BYTES_V1, PreparedAxtIssuanceV1, axt_redemption_argument_v1,
    encode_axt_issuance_v1, prepare_axt_issuance_v1,
};
use iroha_fs::{PrivateDirectory, PublishMode};
use norito::derive::JsonSerialize;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

const PROVE_SCHEMA: &str = "iroha.offline.axt.prove.v1";
const SIGN_SCHEMA: &str = "iroha.offline.axt.sign.v1";
const MAX_TERMS_BYTES: usize = 64 * 1024;

/// Offline steps that turn one exported source call into redeemable AXT spends.
#[derive(Subcommand, Debug)]
pub enum AxtCommand {
    /// Check an exported source call and the issuer's terms, and prove its transfers. Uses no key.
    Prove(ProveArgs),
    /// Verify a proved issuance and sign its spends with the issuer key. Submits nothing.
    Sign(SignArgs),
}

/// Arguments of `iroha offline axt prove`.
#[derive(Args, Debug)]
pub struct ProveArgs {
    /// File written by `iroha3d --check-replay --axt-issuance-request`.
    #[arg(long, value_name = "FILE")]
    bundle: PathBuf,
    /// Lowercase SHA-256 of that file, as the exporting node printed it.
    #[arg(long, value_name = "HEX", value_parser = digest)]
    bundle_sha256: [u8; 32],
    /// JSON file with the descriptor, budget, group, expiry slot and optional first counter.
    #[arg(long, value_name = "JSON")]
    terms: PathBuf,
    /// New file for the unsigned issuance, in an existing owner-private directory.
    #[arg(long, value_name = "NEW_FILE")]
    output: PathBuf,
}

/// Arguments of `iroha offline axt sign`.
#[derive(Args, Debug)]
pub struct SignArgs {
    /// File written by `iroha offline axt prove`.
    #[arg(long, value_name = "FILE")]
    issuance: PathBuf,
    /// Lowercase SHA-256 of that file, as `prove` printed it.
    #[arg(long, value_name = "HEX", value_parser = digest)]
    issuance_sha256: [u8; 32],
    /// Absolute path of the owner-only file with the data space issuer's private key.
    #[arg(long, value_name = "FILE")]
    issuer_key_file: PathBuf,
    /// New file for the contract argument, in an existing owner-private directory.
    #[arg(long, value_name = "NEW_FILE")]
    output: PathBuf,
}

impl Run for AxtCommand {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let report = match self {
            Self::Prove(args) => args.prove(PreparedAxtIssuanceV1::prove)?,
            Self::Sign(args) => args.sign()?,
        };
        let text = report.text();
        print_with_optional_text(context, Some(text), &report)
    }
}

#[derive(Debug, JsonSerialize)]
struct Transfer {
    from: String,
    to: String,
    amount: String,
}

/// Values an operator compares before the next step. Holds no key material.
#[derive(Debug, JsonSerialize)]
struct Report {
    schema: &'static str,
    network_id: String,
    source_height: u64,
    source_call: String,
    asset_dataspace_id: u64,
    asset_definition: String,
    /// In the order the contract must consume them.
    transfers: Vec<Transfer>,
    target_dataspace_id: u64,
    target_code_hash: String,
    issuer: String,
    issuer_public_key: String,
    budget_remaining: String,
    budget_per_use: Option<String>,
    first_handle_counter: u64,
    /// Counter the network must hold when these spends are redeemed equals the first one.
    last_handle_counter: u64,
    expiry_slot: u64,
    /// First ledger time at which the spends can no longer be redeemed.
    expires_at_unix_ms: Option<u64>,
    /// Kotodama call that takes the signed file as its `bytes` argument.
    redeem_with: &'static str,
    file: String,
    size: u64,
    sha256: String,
}

impl Report {
    fn new(
        schema: &'static str,
        issuance: &PreparedAxtIssuanceV1,
        file: &Path,
        bytes: &[u8],
    ) -> Result<Self> {
        let AxtIssuanceBundleV1 { source, authority } = issuance.bundle();
        let terms = issuance.terms();
        let first = issuance.first_handle_counter();
        let transfers = issuance.transfers();
        let count = u64::try_from(transfers.len())?;
        let asset_definition = issuance
            .transfers()
            .next()
            .ok_or_else(|| eyre!("the issuance has no transfer"))?
            .asset_definition_id
            .to_string();
        Ok(Self {
            schema,
            network_id: hex::encode(source.anchor.network_id.as_bytes()),
            source_height: source.anchor.finalized_height,
            source_call: hex::encode(source.receipt.source_tx_commitment),
            asset_dataspace_id: source.anchor.dataspace_id.as_u64(),
            asset_definition,
            transfers: transfers
                .map(|transfer| Transfer {
                    from: transfer.from.clone(),
                    to: transfer.to.clone(),
                    amount: transfer
                        .amount
                        .as_ref()
                        .map_or_else(String::new, ToString::to_string),
                })
                .collect(),
            target_dataspace_id: authority.target.dataspace_id.as_u64(),
            target_code_hash: hex::encode(authority.target.code_hash.as_ref()),
            issuer: authority.context.issuer.to_string(),
            issuer_public_key: authority.issuer_public_key.to_string(),
            budget_remaining: terms.budget.remaining.to_string(),
            budget_per_use: terms.budget.per_use.as_ref().map(ToString::to_string),
            first_handle_counter: first,
            last_handle_counter: first + count - 1,
            expiry_slot: terms.expiry_slot,
            expires_at_unix_ms: terms
                .expiry_slot
                .checked_add(1)
                .and_then(|slot| slot.checked_mul(authority.slot_length_ms)),
            redeem_with: if count == 1 {
                "axt::stage_anchored_spend"
            } else {
                "axt::stage_anchored_pair"
            },
            file: file.display().to_string(),
            size: u64::try_from(bytes.len())?,
            sha256: hex::encode(iroha_crypto::sha256(bytes)),
        })
    }

    fn text(&self) -> String {
        let step = if self.schema == SIGN_SCHEMA {
            "signed"
        } else {
            "proved"
        };
        let expiry = self
            .expires_at_unix_ms
            .map_or_else(String::new, |time| format!(" (Unix ms {time})"));
        let mut text = format!(
            "{step} {} transfer(s) of {} from height {}\nhandle counters {} to {}\nlast ledger slot {}{expiry}\n",
            self.transfers.len(),
            self.asset_definition,
            self.source_height,
            self.first_handle_counter,
            self.last_handle_counter,
            self.expiry_slot,
        );
        for transfer in &self.transfers {
            text.push_str(&format!(
                "{} from {} to {}\n",
                transfer.amount, transfer.from, transfer.to
            ));
        }
        text.push_str(&format!("{}\nsha256 {}", self.file, self.sha256));
        text
    }
}

/// Read one bounded file and require the digest that the previous step printed.
fn pinned(path: &Path, expected: [u8; 32]) -> Result<zeroize::Zeroizing<Vec<u8>>> {
    let bytes = iroha_fs::read_regular(path, MAX_AXT_ISSUANCE_FRAME_BYTES_V1)
        .wrap_err_with(|| format!("cannot read {}", path.display()))?;
    ensure!(
        iroha_crypto::sha256(bytes.as_slice()) == expected,
        "SHA-256 of {} differs from the pinned value",
        path.display()
    );
    Ok(bytes)
}

/// One absent file name under a retained private directory.
struct NewFile {
    parent: PrivateDirectory,
    name: OsString,
    path: PathBuf,
}

impl NewFile {
    /// Refuse an unsafe parent or an existing name before any slow work.
    fn reserve(path: &Path) -> Result<Self> {
        let path = std::path::absolute(path)?;
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            bail!("the output needs a parent directory and a file name");
        };
        let parent = PrivateDirectory::open(parent)
            .wrap_err("the output needs an existing owner-private directory")?;
        ensure!(
            std::fs::symlink_metadata(&path)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound),
            "the output {} already exists or cannot be checked",
            path.display()
        );
        Ok(Self {
            parent,
            name: name.to_owned(),
            path,
        })
    }

    /// Publish the complete file under its new name and read it back.
    fn write(&self, bytes: &[u8]) -> Result<()> {
        self.parent
            .write_atomic(&self.name, bytes, PublishMode::CreateNew)
            .wrap_err_with(|| format!("cannot write {}", self.path.display()))?;
        ensure!(
            self.parent.read(&self.name, bytes.len())?.as_slice() == bytes,
            "{} changed on readback",
            self.path.display()
        );
        Ok(())
    }
}

impl ProveArgs {
    fn prove(
        self,
        prove: impl FnOnce(
            &PreparedAxtIssuanceV1,
        ) -> std::result::Result<
            AxtUnsignedIssuanceV1,
            iroha_core::fastpq::AxtIssuanceErrorV1,
        >,
    ) -> Result<Report> {
        let bytes = pinned(&self.bundle, self.bundle_sha256)?;
        let bundle: AxtIssuanceBundleV1 =
            norito::decode_canonical(&bytes).wrap_err("invalid AXT issuance bundle")?;
        drop(bytes);
        let terms: AxtIssuanceTermsV1 = norito::json::from_slice(
            &iroha_fs::read_regular(&self.terms, MAX_TERMS_BYTES)
                .wrap_err_with(|| format!("cannot read {}", self.terms.display()))?,
        )
        .wrap_err("invalid AXT issuance terms")?;
        let output = NewFile::reserve(&self.output)?;
        let prepared = prepare_axt_issuance_v1(bundle, terms)?;
        let issuance = encode_axt_issuance_v1(&prove(&prepared)?)?;
        let report = Report::new(PROVE_SCHEMA, &prepared, &output.path, &issuance)?;
        output.write(&issuance)?;
        Ok(report)
    }
}

impl SignArgs {
    fn sign(self) -> Result<Report> {
        let bytes = pinned(&self.issuance, self.issuance_sha256)?;
        let issuance: AxtUnsignedIssuanceV1 =
            norito::decode_canonical(&bytes).wrap_err("invalid unsigned AXT issuance")?;
        drop(bytes);
        let output = NewFile::reserve(&self.output)?;
        // The key file stays closed until the whole issuance and its proof are verified.
        let verified = issuance.verify()?;
        let issuer = crate::operator_key::load_account_signing_key_pair(&self.issuer_key_file)?;
        let spends = verified.sign(&issuer)?;
        drop(issuer);
        let argument = axt_redemption_argument_v1(&spends)?;
        let report = Report::new(SIGN_SCHEMA, verified.issuance(), &output.path, &argument)?;
        output.write(&argument)?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests;
