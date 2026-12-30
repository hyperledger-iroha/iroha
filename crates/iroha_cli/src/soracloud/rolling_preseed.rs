//! Distribute a publisher-signed artifact set and collect one verified ingest per host.
//! A host receipt attests to a completed local ingest through the daemon or offline
//! helper. Continued availability depends on the selected host.
use super::*;
use sorafs_manifest::operator_preseed::OperatorPreseedFileV1;

#[cfg(unix)]
#[path = "live_preseed.rs"]
mod live;

const PLAN_DOMAIN: &[u8] = b"iroha.soracloud.inrou.preseed.plan.v1\0";
const INGEST_DOMAIN: &[u8] = b"iroha.soracloud.inrou.preseed.ingest.v1\0";

fn validate_roster(targets: &[SoraInrouPlacementTargetV1], required: usize) -> Result<()> {
    if targets.len() < required.max(SORACLOUD_ARTIFACT_MIN_REPLICAS_V1)
        || targets.len() > OPERATOR_PRESEED_SESSION_MAX_STORES_V1
    {
        return Err(eyre!(
            "rolling Inrou plan requires the full replica and pin roster of {required} to {OPERATOR_PRESEED_SESSION_MAX_STORES_V1} targets"
        ));
    }
    let mut peers = BTreeSet::new();
    for (index, target) in targets.iter().enumerate() {
        target.validate().map_err(|error| eyre!(error))?;
        if !peers.insert(&target.peer_id)
            || (index != 0
                && targets[index - 1].validator_account_id >= target.validator_account_id)
        {
            return Err(eyre!(
                "rolling Inrou targets must have distinct peers and strictly ordered validator identities"
            ));
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Artifact {
    manifest_digest_blake3: String,
    payload_digest_blake3: String,
    content_length: u64,
    files: Vec<OperatorPreseedFileV1>,
}

impl Artifact {
    fn describe(artifact: &PreparedSorafsArtifact) -> Self {
        Self {
            manifest_digest_blake3: artifact.built.digest_hex.clone(),
            payload_digest_blake3: hex::encode(artifact.plan.payload_digest.as_bytes()),
            content_length: artifact.plan.content_length,
            files: artifact
                .plan
                .files
                .iter()
                .map(|file| OperatorPreseedFileV1 {
                    path: file.path.clone(),
                    size: file.size,
                })
                .collect(),
        }
    }

    fn load(
        &self,
        directory: &Path,
        index: usize,
        publisher: &PublicKey,
    ) -> Result<PreparedSorafsArtifact> {
        // Never open a path from the plan. CAR validates logical paths and sizes
        // before offline staging or transmission to the local daemon.
        let bytes = taira_stage_owned_file_bytes(
            &directory.join(format!("{index}.norito")),
            "Inrou manifest",
            sorafs_manifest::MAX_MANIFEST_ENCODED_BYTES as u64,
        )?;
        if hex::encode(blake3::hash(&bytes).as_bytes()) != self.manifest_digest_blake3 {
            return Err(eyre!("Inrou manifest {index} differs from its signed plan"));
        }
        let manifest = sorafs_manifest::decode_manifest_v1_canonical(&bytes)?;
        let pin_minimum = u16::try_from(SORACLOUD_ARTIFACT_MIN_REPLICAS_V1)?;
        validate_manifest(
            &manifest,
            &PinPolicyConstraints {
                min_replicas_floor: pin_minimum,
                max_replicas_ceiling: Some(pin_minimum),
                require_council_signatures: true,
                ..PinPolicyConstraints::default()
            },
        )?;
        let (algorithm, key_bytes) = publisher.try_to_bytes()?;
        if manifest.content_length != self.content_length
            || algorithm != iroha_crypto::Algorithm::Ed25519
            || manifest.governance.council_signatures.len() != 1
            || manifest.governance.council_signatures[0].signer.as_slice() != key_bytes
        {
            return Err(eyre!(
                "Inrou manifest {index} has the wrong publisher or content length"
            ));
        }
        let payload = taira_stage_owned_file_bytes(
            &directory.join(format!("{index}.bin")),
            "Inrou payload",
            self.content_length,
        )?;
        let files = self
            .files
            .iter()
            .map(|file| FilePlan {
                path: file.path.clone(),
                size: file.size,
                first_chunk: 0,
                chunk_count: 0,
            })
            .collect();
        let plan = CarBuildPlan::from_payload_reader(
            chunker_registry::default_descriptor().profile,
            files,
            &mut payload.as_slice(),
        )?;
        if plan.content_length != self.content_length
            || hex::encode(plan.payload_digest.as_bytes()) != self.payload_digest_blake3
        {
            return Err(eyre!("Inrou payload {index} differs from its signed plan"));
        }
        Ok(PreparedSorafsArtifact {
            description: format!("rolling Inrou artifact {index}"),
            plan,
            payload,
            built: BuiltSorafsManifest {
                manifest,
                bytes,
                digest_hex: self.manifest_digest_blake3.clone(),
            },
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Plan {
    schema_version: u16,
    network_id: String,
    placements: Vec<SoraInrouPlacementTargetV1>,
    max_capacity_bytes: u64,
    artifacts: Vec<Artifact>,
}

#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct SignedPlan {
    plan: Plan,
    publisher: ManifestProvenance,
}

fn validate_artifact_inventory(artifacts: &[Artifact], capacity: u64) -> Result<()> {
    if artifacts.is_empty()
        || artifacts.len() > OPERATOR_PRESEED_SESSION_MAX_ARTIFACTS_V1
        || artifacts
            .windows(2)
            .any(|pair| pair[0].manifest_digest_blake3 >= pair[1].manifest_digest_blake3)
    {
        return Err(eyre!(
            "invalid artifact count or order in signed Inrou preseed plan"
        ));
    }
    let mut remaining = capacity;
    for artifact in artifacts {
        if artifact.content_length == 0
            || artifact.content_length > sorafs_car::streaming_input::MAX_STREAMING_INPUT_BYTES
            || artifact.files.is_empty()
            || artifact
                .files
                .iter()
                .try_fold(0_u64, |sum, file| sum.checked_add(file.size))
                != Some(artifact.content_length)
        {
            return Err(eyre!("invalid file lengths in signed Inrou preseed plan"));
        }
        remaining = remaining
            .checked_sub(artifact.content_length)
            .ok_or_else(|| eyre!("signed Inrou preseed plan exceeds the store capacity"))?;
    }
    Ok(())
}

impl SignedPlan {
    fn verify(&self, network: &str, publisher: &PublicKey, required: usize) -> Result<()> {
        let plan = &self.plan;
        if plan.schema_version != 1
            || plan.network_id != network
            || self.publisher.signer != *publisher
        {
            return Err(eyre!(
                "unexpected Inrou preseed plan version, network or publisher"
            ));
        }
        self.publisher
            .signature
            .verify(publisher, &signing_bytes(PLAN_DOMAIN, plan)?)?;
        validate_roster(&plan.placements, required)?;
        validate_artifact_inventory(&plan.artifacts, plan.max_capacity_bytes)
    }

    fn export(
        plan: Plan,
        publisher: &KeyPair,
        directory: &Path,
        artifacts: &[&PreparedSorafsArtifact],
    ) -> Result<PathBuf> {
        let signed = Self {
            publisher: signed_manifest_provenance(publisher, &signing_bytes(PLAN_DOMAIN, &plan)?)?,
            plan,
        };
        signed.verify(
            &signed.plan.network_id,
            publisher.public_key(),
            SORACLOUD_ARTIFACT_MIN_REPLICAS_V1,
        )?;
        publish_private_directory(directory, "portable Inrou plan", |stage| {
            for (index, artifact) in artifacts.iter().enumerate() {
                write_taira_stage_file(
                    &stage.join(format!("{index}.norito")),
                    &artifact.built.bytes,
                )?;
                write_taira_stage_file(&stage.join(format!("{index}.bin")), &artifact.payload)?;
            }
            write_inrou_preseed_qualification_file(&stage.join("plan.json"), &signed)?;
            Ok(())
        })?;
        Ok(directory.join("plan.json"))
    }
}

pub(super) enum PreseedPreparation {
    Local(ValidatedInrouOperatorPreseed),
    Rolling {
        placements: Vec<SoraInrouPlacementTargetV1>,
        capacity: NonZeroU64,
    },
}

impl PreseedPreparation {
    pub(super) fn new(
        required: usize,
        mut placements: Vec<SoraInrouPlacementTargetV1>,
        stores: &[InrouOperatorPreseedTargetArg],
        capacity: Option<NonZeroU64>,
        helper: Option<&Path>,
        digest: Option<&str>,
    ) -> Result<Self> {
        if placements.is_empty() {
            return validate_inrou_operator_preseed(
                Some(required),
                stores,
                capacity,
                helper,
                digest,
            )?
            .map(Self::Local)
            .ok_or_else(|| eyre!("missing Inrou preseed configuration"));
        }
        if !stores.is_empty() || helper.is_some() || digest.is_some() {
            return Err(eyre!(
                "portable Inrou preseed export must not specify local stores or helper"
            ));
        }
        placements
            .sort_by(|left, right| left.validator_account_id.cmp(&right.validator_account_id));
        validate_roster(&placements, required)?;
        let capacity = capacity
            .ok_or_else(|| eyre!("portable plan requires --inrou-preseed-max-capacity-bytes"))?;
        Ok(Self::Rolling {
            placements,
            capacity,
        })
    }

    /// Reject an unusable output path before the images are packaged and imported.
    pub(super) fn check_output(&self, output: &Path) -> Result<()> {
        match self {
            Self::Local(_) => inrou_preseed_qualification_output_directory(output).map(drop),
            Self::Rolling { .. } if !output.is_absolute() => Err(eyre!(
                "portable Inrou plan requires an absolute output directory"
            )),
            Self::Rolling { .. } if fs::symlink_metadata(output).is_ok() => Err(eyre!(
                "portable Inrou plan output `{}` already exists. Name a new directory",
                output.display()
            )),
            Self::Rolling { .. } => Ok(()),
        }
    }

    pub(super) fn placement_targets(&self) -> BTreeSet<SoraInrouPlacementTargetV1> {
        match self {
            Self::Local(config) => config.placement_targets(),
            Self::Rolling { placements, .. } => placements.iter().cloned().collect(),
        }
    }

    pub(super) fn finish(
        self,
        artifacts: &[&PreparedSorafsArtifact],
        output: &Path,
        timeout: u64,
        key: &KeyPair,
    ) -> Result<InrouPreseedQualificationOutput> {
        let (status, path, receipt) = match self {
            Self::Local(config) => {
                let session =
                    start_inrou_operator_preseed_session(Some(&config), artifacts, timeout)?
                        .ok_or_else(|| eyre!("missing offline Inrou preseed session"))?;
                let receipt = session.finish()?;
                let (path, _) = write_inrou_preseed_qualification_file(output, &receipt)?;
                ("qualified_offline", path, Some(receipt))
            }
            Self::Rolling {
                placements,
                capacity,
            } => {
                let plan = Plan {
                    schema_version: 1,
                    network_id: soracloud_submission_config()?.network_id.to_string(),
                    placements,
                    max_capacity_bytes: capacity.get(),
                    artifacts: artifacts
                        .iter()
                        .map(|artifact| Artifact::describe(artifact))
                        .collect(),
                };
                (
                    "awaiting_host_receipts",
                    SignedPlan::export(plan, key, output, artifacts)?,
                    None,
                )
            }
        };
        Ok(InrouPreseedQualificationOutput {
            status: status.to_owned(),
            receipt_path: path.to_string_lossy().into_owned(),
            receipt,
            guests: Vec::new(),
            notes: Vec::new(),
        })
    }
}

/// Arguments for a single validator's local ingest of a portable release.
#[derive(clap::Args, Debug)]
pub struct InrouPreseedHostArgs {
    /// Absolute path to plan.json inside the publisher's private exported directory.
    #[arg(long, value_name = "PATH")]
    plan: PathBuf,
    /// Independently trusted deployment public key for the signed release plan.
    #[arg(long, value_name = "PUBLIC_KEY")]
    publisher: PublicKey,
    /// This validator's binding and canonical local store root.
    #[arg(long = "inrou-preseed-target", value_name = "VALIDATOR,PEER,PATH")]
    target: InrouOperatorPreseedTargetArg,
    /// Actual capacity configured on this host.
    #[arg(long = "inrou-preseed-max-capacity-bytes", value_name = "BYTES")]
    capacity: NonZeroU64,
    /// Submit directly to the running local daemon's private Unix socket.
    #[arg(long, conflicts_with_all = ["helper", "helper_sha256"])]
    online: bool,
    /// Absolute path to this host's sorafs-node helper for offline ingest.
    #[arg(
        long = "inrou-preseed-helper",
        value_name = "PATH",
        required_unless_present = "online"
    )]
    helper: Option<PathBuf>,
    /// Trusted lowercase SHA-256 of the offline helper.
    #[arg(
        long = "inrou-preseed-helper-sha256",
        value_name = "HEX",
        required_unless_present = "online"
    )]
    helper_sha256: Option<String>,
    /// Absolute owner-only file for the validator's signed receipt.
    #[arg(long, value_name = "PATH")]
    receipt_out: PathBuf,
    /// Online connect and transfer deadline (1–3600 seconds) or offline helper phase timeout.
    #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u64).range(1..))]
    timeout_secs: u64,
}

#[derive(Debug, Clone, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Ingest {
    release: SignedPlan,
    target: SoraInrouPlacementTargetV1,
    // Binds the validator's path-bearing store receipt without disclosing the path.
    session_digest: Hash,
}

#[derive(Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct SignedIngest {
    ingest: Ingest,
    validator: ManifestProvenance,
}

fn read_canonical<T: JsonSerialize + JsonDeserialize>(path: &Path) -> Result<(T, Vec<u8>)> {
    let bytes = read_inrou_preseed_qualification_file(path)?;
    let value = json::from_slice::<T>(&bytes)?;
    if json::to_vec(&value)? != bytes {
        return Err(eyre!("rolling Inrou evidence must be canonical JSON"));
    }
    Ok((value, bytes))
}

impl InrouPreseedHostArgs {
    pub(super) fn run(self, key: &KeyPair, network: &str) -> Result<SignedIngest> {
        let (release, _) = read_canonical::<SignedPlan>(&self.plan)?;
        release.verify(network, &self.publisher, SORACLOUD_ARTIFACT_MIN_REPLICAS_V1)?;
        let target = self
            .target
            .canonical_placement()
            .map_err(eyre::Report::msg)?;
        if self.capacity.get() != release.plan.max_capacity_bytes
            || target.validator_account_id != AccountId::new(key.public_key().clone())
            || !release.plan.placements.contains(&target)
        {
            return Err(eyre!(
                "Inrou host signer, placement or capacity differs from signed plan"
            ));
        }
        inrou_preseed_qualification_output_directory(&self.receipt_out)?;
        if fs::symlink_metadata(&self.receipt_out).is_ok() {
            let (existing, _) = read_canonical::<SignedIngest>(&self.receipt_out)?;
            if existing.ingest.release != release || existing.ingest.target != target {
                return Err(eyre!(
                    "--receipt-out `{}` holds the receipt of another release or host",
                    self.receipt_out.display()
                ));
            }
        }
        enum Transport {
            Offline(ValidatedInrouOperatorPreseed),
            #[cfg(unix)]
            Online(live::Store),
        }
        let transport = if self.online {
            if self.helper.is_some() || self.helper_sha256.is_some() {
                return Err(eyre!("--online excludes offline preseed helper options"));
            }
            #[cfg(not(unix))]
            return Err(eyre!("--online Inrou preseed requires Unix"));
            #[cfg(unix)]
            Transport::Online(live::Store::open(&self.target.data_dir, self.timeout_secs)?)
        } else {
            Transport::Offline(
                validate_inrou_operator_preseed(
                    Some(1),
                    &[self.target],
                    Some(self.capacity),
                    self.helper.as_deref(),
                    self.helper_sha256.as_deref(),
                )?
                .ok_or_else(|| eyre!("missing Inrou host preseed configuration"))?,
            )
        };
        let directory = self
            .plan
            .parent()
            .ok_or_else(|| eyre!("missing portable plan directory"))?;
        validate_taira_stage_owned_entry(directory, true, "Inrou plan directory")?;
        let prepared = release
            .plan
            .artifacts
            .iter()
            .enumerate()
            .map(|(index, artifact)| artifact.load(directory, index, &self.publisher))
            .collect::<Result<Vec<_>>>()?;
        let artifacts = prepared.iter().collect::<Vec<_>>();
        let receipt = match transport {
            Transport::Offline(config) => {
                let session = start_inrou_operator_preseed_session(
                    Some(&config),
                    &artifacts,
                    self.timeout_secs,
                )?
                .ok_or_else(|| eyre!("missing Inrou host session"))?;
                session.finish()?
            }
            #[cfg(unix)]
            Transport::Online(store) => {
                store.submit(&target, self.capacity, &artifacts, key, network)?
            }
        };
        let ingest = Ingest {
            release,
            target,
            session_digest: Hash::new(json::to_vec(&receipt)?),
        };
        let signed = SignedIngest {
            validator: signed_manifest_provenance(key, &signing_bytes(INGEST_DOMAIN, &ingest)?)?,
            ingest,
        };
        write_inrou_preseed_qualification_file(&self.receipt_out, &signed)?;
        Ok(signed)
    }
}

pub(super) enum PublicationQualification {
    Local(LoadedInrouPreseedQualification),
    Rolling {
        release: SignedPlan,
        sources: Vec<(PathBuf, Vec<u8>)>,
    },
}

pub(super) fn load_publication_qualification(
    required: Option<usize>,
    local: Option<&Path>,
    hosts: &[PathBuf],
    publisher: &PublicKey,
) -> Result<Option<PublicationQualification>> {
    if hosts.is_empty() {
        return Ok(
            load_inrou_preseed_qualification(required, local)?.map(PublicationQualification::Local)
        );
    }
    let required = required.ok_or_else(|| eyre!("host receipts require an Inrou publication"))?;
    if local.is_some() {
        return Err(eyre!("cannot mix local and rolling Inrou evidence"));
    }
    PublicationQualification::merge(
        required,
        hosts,
        publisher,
        &soracloud_submission_config()?.network_id.to_string(),
    )
    .map(Some)
}

impl PublicationQualification {
    fn merge(
        required: usize,
        paths: &[PathBuf],
        publisher: &PublicKey,
        network: &str,
    ) -> Result<Self> {
        if paths.len() < required.max(SORACLOUD_ARTIFACT_MIN_REPLICAS_V1)
            || paths.len() > OPERATOR_PRESEED_SESSION_MAX_STORES_V1
        {
            return Err(eyre!("insufficient or excessive rolling Inrou receipts"));
        }
        let mut agreed = None;
        let mut seen = BTreeSet::new();
        let mut sources = Vec::with_capacity(paths.len());
        for path in paths {
            let (signed, bytes) = read_canonical::<SignedIngest>(path)?;
            signed.ingest.release.verify(network, publisher, required)?;
            signed.validator.signature.verify(
                &signed.validator.signer,
                &signing_bytes(INGEST_DOMAIN, &signed.ingest)?,
            )?;
            let Ingest {
                release, target, ..
            } = signed.ingest;
            if release.plan.placements.len() != paths.len()
                || !release.plan.placements.contains(&target)
                || target.validator_account_id != AccountId::new(signed.validator.signer)
                || !seen.insert(target.validator_account_id)
                || agreed.as_ref().is_some_and(|previous| previous != &release)
            {
                return Err(eyre!(
                    "rolling Inrou evidence must cover each signed target exactly once for one release"
                ));
            }
            agreed = Some(release);
            sources.push((path.clone(), bytes));
        }
        Ok(Self::Rolling {
            release: agreed.ok_or_else(|| eyre!("missing rolling Inrou receipts"))?,
            sources,
        })
    }

    pub(super) fn placement_targets(&self) -> BTreeSet<SoraInrouPlacementTargetV1> {
        match self {
            Self::Local(local) => local.placement_targets(),
            Self::Rolling { release, .. } => release.plan.placements.iter().cloned().collect(),
        }
    }

    pub(super) fn require_exact_artifacts(
        &self,
        artifacts: &[&PreparedSorafsArtifact],
    ) -> Result<()> {
        match self {
            Self::Local(local) => local.require_exact_artifacts(artifacts),
            Self::Rolling { release, .. } => {
                if release
                    .plan
                    .artifacts
                    .iter()
                    .cloned()
                    .ne(artifacts.iter().map(|item| Artifact::describe(item)))
                {
                    return Err(eyre!(
                        "rolling Inrou plan differs from exact prepared artifacts. {PRESEED_MISMATCH_HELP}"
                    ));
                }
                Ok(())
            }
        }
    }

    pub(super) fn revalidate(&self) -> Result<()> {
        match self {
            Self::Local(local) => local.revalidate(),
            Self::Rolling { sources, .. } => {
                for (path, bytes) in sources {
                    if read_inrou_preseed_qualification_file(path)? != *bytes {
                        return Err(eyre!(
                            "rolling Inrou host receipt changed before publication"
                        ));
                    }
                }
                Ok(())
            }
        }
    }
}

#[test]
fn rolling_preseed_checks_total_capacity_and_file_lengths_before_loading() {
    let artifact = |digest: &str| Artifact {
        manifest_digest_blake3: digest.repeat(32),
        payload_digest_blake3: "ff".repeat(32),
        content_length: 3,
        files: vec![OperatorPreseedFileV1 {
            path: vec![],
            size: 3,
        }],
    };
    let mut artifacts = [artifact("01"), artifact("02")];
    validate_artifact_inventory(&artifacts, 6).unwrap();
    assert!(validate_artifact_inventory(&artifacts, 5).is_err());
    artifacts.reverse();
    assert!(validate_artifact_inventory(&artifacts, 6).is_err());
    artifacts.reverse();
    artifacts[0].files[0].size = 2;
    assert!(validate_artifact_inventory(&artifacts, 6).is_err());
    artifacts[0].files.push(OperatorPreseedFileV1 {
        path: vec![],
        size: u64::MAX,
    });
    assert!(validate_artifact_inventory(&artifacts, 6).is_err());
}
