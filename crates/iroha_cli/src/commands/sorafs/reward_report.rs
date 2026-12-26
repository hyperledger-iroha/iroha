//! Reproducible reward reports: writing, signing and later verification.
//!
//! A report holds no generation time, so the same inputs always give the same bytes. A signature
//! identifies the operator. It proves nothing about the content, so verification always
//! recalculates the report from its inputs as well.
use super::*;
use eyre::ensure;
use iroha_crypto::{PublicKey, Signature};
use norito::json::JsonSerialize;

/// Largest report accepted for signing or verification.
const MAX_REPORT_BYTES: usize = 1024 * 1024 * 1024;
const SIGNATURE_CONTEXT: &str = "iroha.soranet.reward-report.v1";
pub(super) const SHADOW_RUN_KIND: &str = "soranet-reward-shadow-run-v1";
pub(super) const RECONCILIATION_KIND: &str = "soranet-reward-reconciliation-v1";

/// Where a recalculated report goes, or what it is checked against.
#[derive(Debug, Default, clap::Args)]
pub struct RewardReportArgs {
    /// Write a complete report to this new file.
    #[arg(long, value_name = "PATH", conflicts_with = "verify_report")]
    pub report_out: Option<PathBuf>,
    /// Recalculate the report and require this file to be identical and correctly signed.
    #[arg(long, value_name = "PATH", requires_all = ["signature", "public_key"])]
    pub verify_report: Option<PathBuf>,
    /// Detached signature created by `sign-report`.
    #[arg(long, value_name = "PATH", requires = "verify_report")]
    pub signature: Option<PathBuf>,
    /// Independently obtained public key of the report signer.
    #[arg(long, value_name = "PUBLIC_KEY", requires = "verify_report")]
    pub public_key: Option<String>,
}

fn read_report(path: &Path) -> Result<Vec<u8>> {
    iroha_fs::read_regular(path, MAX_REPORT_BYTES)
        .map(|bytes| bytes.to_vec())
        .wrap_err_with(|| format!("failed to read reward report `{}`", path.display()))
}

fn encode(report: &impl JsonSerialize) -> Result<Vec<u8>> {
    let mut bytes =
        norito::json::to_vec_pretty(report).wrap_err("failed to encode reward report")?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn signed_digest(report: &[u8]) -> [u8; 32] {
    blake3::derive_key(SIGNATURE_CONTEXT, report)
}

impl RewardReportArgs {
    /// Version that a recalculated report must name. A recorded report keeps its own.
    pub(super) fn tool_version(&self) -> Result<String> {
        let Some(path) = &self.verify_report else {
            return Ok(env!("CARGO_PKG_VERSION").to_owned());
        };
        let recorded: Value = norito::json::from_slice(&read_report(path)?)
            .wrap_err("failed to parse the reward report")?;
        recorded
            .get("tool_version")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| eyre!("the reward report names no tool version"))
    }

    /// Print the report, then write or verify it. A report with open problems fails and is never
    /// written, so it cannot be mistaken for evidence.
    pub(super) fn finish<C: RunContext>(
        &self,
        context: &mut C,
        report: &impl JsonSerialize,
        clean: bool,
        pretty: bool,
    ) -> Result<()> {
        output_summary(context, report, pretty)?;
        ensure!(clean, "the reward report lists unresolved problems");
        let bytes = encode(report)?;
        if let Some(path) = &self.report_out {
            reward_exports::publish_file(path, &bytes)?;
        }
        if let Some(path) = &self.verify_report {
            let (Some(signature), Some(key)) = (&self.signature, &self.public_key) else {
                return Err(eyre!("--verify-report needs --signature and --public-key"));
            };
            ensure!(
                read_report(path)? == bytes,
                "the recorded report differs from the recalculated report"
            );
            let key: PublicKey = key
                .parse()
                .map_err(|err| eyre!("invalid --public-key: {err}"))?;
            let signature = iroha_fs::read_regular(signature, 64 * 1024)
                .wrap_err("failed to read the report signature")?;
            let signature = Signature::from_hex(std::str::from_utf8(&signature)?.trim())
                .map_err(|err| eyre!("invalid report signature: {err}"))?;
            signature
                .verify(&key, &signed_digest(&bytes))
                .map_err(|err| eyre!("the report signature does not verify: {err}"))?;
        }
        Ok(())
    }
}

/// Sign a complete shadow-run or reconciliation report with the configured client key.
#[derive(clap::Args, Debug)]
pub struct IncentivesServiceSignReportArgs {
    /// Report written by `shadow-run` or `reconcile`.
    #[arg(long, value_name = "PATH")]
    pub report: PathBuf,
    /// New file for the detached hexadecimal signature.
    #[arg(long, value_name = "PATH")]
    pub signature_out: PathBuf,
}

impl Run for IncentivesServiceSignReportArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        ensure!(
            context.has_client_config(),
            "signing a reward report needs the signer's client configuration"
        );
        let bytes = read_report(&self.report)?;
        let report: Value =
            norito::json::from_slice(&bytes).wrap_err("failed to parse the reward report")?;
        let kind = report.get("kind").and_then(Value::as_str);
        ensure!(
            matches!(kind, Some(SHADOW_RUN_KIND | RECONCILIATION_KIND))
                && report.get("clean").and_then(Value::as_bool) == Some(true),
            "expected a complete reward shadow-run or reconciliation report"
        );
        let key_pair = &context.config().key_pair;
        let signature = Signature::try_new(key_pair.private_key(), &signed_digest(&bytes))
            .map_err(|err| eyre!("cannot sign the reward report: {err}"))?;
        let mut encoded = hex::encode(signature.payload());
        encoded.push('\n');
        reward_exports::publish_file(&self.signature_out, encoded.as_bytes())?;
        let public_key = key_pair.public_key().to_string();
        let report = blake3::hash(&bytes).to_hex().to_string();
        context.print_data(&norito::json!({
            "public_key": public_key,
            "report_blake3": report,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::sorafs::tests::TestContext;

    #[test]
    fn incentives_sign_report_accepts_only_complete_reports() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report.json");
        let signature = dir.path().join("report.sig");
        let sign = |report: &str| {
            fs::write(&path, report).unwrap();
            IncentivesServiceSignReportArgs {
                report: path.clone(),
                signature_out: signature.clone(),
            }
            .run(&mut TestContext::new())
        };
        for refused in [
            "{}",
            r#"{"kind":"other","clean":true}"#,
            r#"{"kind":"soranet-reward-shadow-run-v1"}"#,
            r#"{"kind":"soranet-reward-shadow-run-v1","clean":false}"#,
        ] {
            assert!(sign(refused).is_err());
            assert!(!signature.exists());
        }
        sign(r#"{"kind":"soranet-reward-reconciliation-v1","clean":true}"#).unwrap();
        assert!(signature.is_file());
        // A second report never replaces an existing signature.
        assert!(sign(r#"{"kind":"soranet-reward-shadow-run-v1","clean":true}"#).is_err());
    }

    #[test]
    fn incentives_report_signature_is_bound_to_its_context() {
        let bytes = b"report";
        assert_ne!(signed_digest(bytes), *blake3::hash(bytes).as_bytes());
        assert_ne!(signed_digest(bytes), signed_digest(b"other"));
    }

    #[test]
    fn incentives_report_out_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report.json");
        let args = RewardReportArgs {
            report_out: Some(path.clone()),
            ..RewardReportArgs::default()
        };
        let mut context = TestContext::new();
        let first = norito::json!({ "total": 1 });
        // A report with problems fails the command and is only printed.
        assert!(args.finish(&mut context, &first, false, false).is_err());
        assert_eq!(context.outputs().len(), 1);
        assert!(!path.exists());
        args.finish(&mut context, &first, true, false).unwrap();
        // The identical report is a harmless repetition.
        args.finish(&mut context, &first, true, false).unwrap();
        let bytes = fs::read(&path).unwrap();
        let second = norito::json!({ "total": 2 });
        assert!(args.finish(&mut context, &second, true, false).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}
