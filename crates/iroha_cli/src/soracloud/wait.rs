//! Save the confirmed transaction before follow-up reads and resume observation with GETs only.
use super::*;
use readiness::ExpectedInrouRevision;

const RECEIPT_DOMAIN: &[u8] = b"iroha.soracloud.inrou.wait.v1\0";
const RECEIPT_LIMIT: usize = 1024 * 1024;

#[derive(Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct AppRevision {
    app_name: Name,
    app_version: String,
    manifest_hash: Hash,
}

#[derive(Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Release {
    schema_version: u16,
    network_id: String,
    submission: SoracloudMutationSubmissionReceiptV1,
    #[norito(required)]
    app: Option<AppRevision>,
    services: Vec<ExpectedInrouRevision>,
}

#[derive(Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Receipt {
    release: Release,
    publisher: ManifestProvenance,
}

/// Retain the original private parent through submission. Never replace another release.
pub(super) struct ReceiptOutput {
    directory: iroha_fs::PrivateDirectory,
    name: std::ffi::OsString,
}

impl ReceiptOutput {
    fn open(path: &Path) -> Result<Self> {
        if !path.is_absolute() {
            return Err(eyre!("an Inrou release receipt requires an absolute path"));
        }
        let name = path
            .file_name()
            .ok_or_else(|| eyre!("expected a receipt file name"))?;
        let directory = iroha_fs::PrivateDirectory::open(
            path.parent()
                .ok_or_else(|| eyre!("expected a receipt directory"))?,
        )
        .wrap_err("open owner-only Inrou release receipt directory")?;
        Ok(Self {
            directory,
            name: name.to_owned(),
        })
    }

    pub(super) fn prepare(path: Option<&Path>, has_inrou: bool) -> Result<Option<Self>> {
        let Some(path) = path else { return Ok(None) };
        if !has_inrou {
            return Err(eyre!(
                "--receipt-out requires an Inrou service in this release"
            ));
        }
        let output = Self::open(path)?;
        if output
            .directory
            .read_optional(&output.name, RECEIPT_LIMIT)?
            .is_some()
        {
            return Err(eyre!(
                "--receipt-out already exists. Use soracloud wait to check a submitted release"
            ));
        }
        Ok(Some(output))
    }

    pub(super) fn save(
        self,
        payload: &json::Value,
        app: Option<&SoraAppInfraManifestV1>,
        services: Vec<ExpectedInrouRevision>,
    ) -> Result<()> {
        let submission = decode_soracloud_submission_receipt(payload)?;
        let tx = submission.submitted_tx_hash;
        let write = || -> Result<()> {
            let config = soracloud_submission_config()?;
            let release = Release {
                schema_version: 1,
                network_id: config.network_id.to_string(),
                submission,
                app: app.map(|manifest| AppRevision {
                    app_name: manifest.app_name.clone(),
                    app_version: manifest.app_version.clone(),
                    manifest_hash: manifest.manifest_hash(),
                }),
                services,
            };
            let publisher = signed_manifest_provenance(
                &config.key_pair,
                &signing_bytes(RECEIPT_DOMAIN, &release)?,
            )?;
            let bytes = json::to_vec(&Receipt { release, publisher })?;
            if bytes.len() > RECEIPT_LIMIT {
                return Err(eyre!("Inrou release receipt exceeds its size limit"));
            }
            self.directory
                .write_atomic(&self.name, &bytes, iroha_fs::PublishMode::CreateNew)?;
            Ok(())
        };
        write().wrap_err_with(|| format!(
            "transaction `{tx}` committed but saving the Inrou release receipt failed. Check status before retrying"
        ))
    }

    fn load(self) -> Result<Release> {
        let bytes = self.directory.read(&self.name, RECEIPT_LIMIT)?;
        let receipt: Receipt = json::from_slice(&bytes)?;
        if json::to_vec(&receipt)? != *bytes {
            return Err(eyre!("Inrou release receipt is not canonical"));
        }
        let Receipt { release, publisher } = receipt;
        let config = soracloud_submission_config()?;
        release.submission.validate()?;
        if release.schema_version != 1
            || release.network_id != config.network_id.to_string()
            || release.submission.authority != config.account
            || publisher.signer != *config.key_pair.public_key()
            || release.services.is_empty()
            || (release.app.is_none() && release.services.len() != 1)
        {
            return Err(eyre!(
                "unexpected Inrou release receipt version, network, publisher or targets"
            ));
        }
        publisher
            .signature
            .verify(
                config.key_pair.public_key(),
                &signing_bytes(RECEIPT_DOMAIN, &release)?,
            )
            .wrap_err("invalid Inrou release receipt signature")?;
        Ok(release)
    }
}

/// Arguments for the read-only `soracloud wait` command.
#[derive(Debug, clap::Args)]
pub struct WaitArgs {
    /// Absolute path to the owner-only release receipt saved by --receipt-out.
    #[arg(long, value_name = "PATH")]
    receipt: PathBuf,
    /// Torii base URL for authenticated status reads.
    #[arg(long, value_name = "URL")]
    torii_url: String,
    /// Optional API token sent as `x-api-token`.
    #[arg(long, value_name = "TOKEN")]
    api_token: Option<String>,
    /// Total polling deadline in seconds, including all status requests (1 to 3600).
    #[arg(long, default_value_t = 120, value_parser = clap::value_parser!(u64).range(1..=3600))]
    timeout_secs: u64,
}

#[derive(Debug, JsonSerialize)]
struct ServiceObservation {
    service_name: String,
    revision_confirmed: bool,
    desired_replicas: u16,
    healthy_replicas: Option<u16>,
    missing_replicas: Option<u16>,
}

#[derive(Debug, JsonSerialize)]
pub(super) struct WaitOutput {
    release: Release,
    app_revision_confirmed: Option<bool>,
    services: Vec<ServiceObservation>,
    ready: bool,
    timed_out: bool,
}

impl WaitOutput {
    fn observe(
        &mut self,
        snapshot: Option<&NetworkControlPlaneSnapshotV1>,
        app_confirmed: Option<bool>,
    ) -> Result<()> {
        self.app_revision_confirmed = app_confirmed;
        self.services.clear();
        self.ready = app_confirmed != Some(false);
        for target in &self.release.services {
            let mut entries = snapshot
                .into_iter()
                .flat_map(|state| &state.services)
                .filter(|entry| entry.service_name == target.service_name);
            let report = entries
                .next()
                .and_then(|entry| entry.inrou_readiness.as_ref())
                .filter(|report| target.matches(report));
            if entries.next().is_some() {
                return Err(eyre!(
                    "ambiguous Soracloud service status for `{}`",
                    target.service_name
                ));
            }
            self.ready &= report.is_some_and(|report| report.ready);
            self.services.push(ServiceObservation {
                service_name: target.service_name.clone(),
                revision_confirmed: report.is_some(),
                desired_replicas: target.desired_replicas,
                healthy_replicas: report.map(|report| report.healthy_replicas),
                missing_replicas: report
                    .map(|report| target.desired_replicas - report.healthy_replicas),
            });
        }
        Ok(())
    }
}

impl WaitArgs {
    fn get(&self, endpoint: reqwest::Url, deadline: Instant) -> Result<Option<json::Value>> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(None);
        }
        let context = "Torii Soracloud readiness status";
        let (_, status, content_type, body) = match send_torii_soracloud_authenticated_get(
            endpoint,
            self.api_token.as_deref(),
            remaining,
            context,
        ) {
            Err(error)
                if error
                    .downcast_ref::<reqwest::Error>()
                    .is_some_and(reqwest::Error::is_timeout) =>
            {
                return Ok(None);
            }
            result => result?,
        };
        decode_exact_torii_json_success(status, content_type.as_ref(), &body, context).map(Some)
    }

    pub(super) fn execute(self) -> Result<WaitOutput> {
        let release = ReceiptOutput::open(&self.receipt)?.load()?;
        let base = reqwest::Url::parse(&self.torii_url).wrap_err("invalid --torii-url")?;
        let deadline = Instant::now() + Duration::from_secs(self.timeout_secs);
        let mut output = WaitOutput {
            release,
            app_revision_confirmed: None,
            services: Vec::new(),
            ready: false,
            timed_out: false,
        };
        output.observe(None, output.release.app.as_ref().map(|_| false))?;
        while let Some(status) = self.get(base.join("v1/soracloud/status")?, deadline)? {
            let (_, snapshot) = decode_network_control_plane_snapshot(&status)?;
            let app_confirmed = if let Some(expected) = &output.release.app {
                let Some(apps) = self.get(base.join("v1/soracloud/apps/status")?, deadline)? else {
                    break;
                };
                let apps = decode_app_infra_status(&apps)?;
                // The app decoder already rejects duplicate names and verifies manifest hashes.
                Some(apps.apps.iter().any(|app| {
                    app.app_name == expected.app_name
                        && (app.current_manifest_hash, &app.current_app_version)
                            == (expected.manifest_hash, &expected.app_version)
                }))
            } else {
                None
            };
            if Instant::now() >= deadline {
                break;
            }
            output.observe(Some(&snapshot), app_confirmed)?;
            if output.ready {
                return Ok(output);
            }
            std::thread::sleep(
                Duration::from_millis(500).min(deadline.saturating_duration_since(Instant::now())),
            );
        }
        output.timed_out = true;
        Ok(output)
    }

    pub(super) fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let output = self.execute()?;
        context.print_data(&output)?;
        if output.timed_out {
            return Err(eyre!(
                "timed out waiting for Inrou readiness for transaction `{}`. Retry soracloud wait with the same receipt",
                output.release.submission.submitted_tx_hash
            ));
        }
        Ok(())
    }
}
