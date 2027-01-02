//! Replacements that fail before or while a validator's state is moved, on a simulated guest.
//!
//! The predecessor is the usual one of a replacement: four running validators whose state roots
//! still carry the marker of the reset that created them. The tests run the real plan, journal
//! and host actions; only the guest's paths, its root user and its service manager are simulated.

use super::super::executor_model::{
    DurableJournal, ExecutionStep, ResetTransport, execute_plan, tests::admitted,
};
use super::{
    simulated_guest::{LEDGER, SimulatedGuest},
    *,
};

const PRIOR_COMMIT: &str = "4444444444444444444444444444444444444444";
const MARKER: &str = ".public-reset-generated-v1.json";
const FAULT: &str = "simulated fault";
const OWNED: &str = "a replacement owns the guest";

/// Point at which a replacement fails. The first validator has always completed the step.
#[derive(Clone, Copy, Debug)]
enum Fault {
    /// The connection drops before the guest sees the first artifact.
    Upload,
    /// The connection drops after the second validator's first artifact.
    Stage,
    /// The second validator never receives its stop.
    Stop,
    /// The second validator's dispatcher dies between its release and its unit.
    Install,
    /// The second validator's dispatcher dies after it moved the original state away.
    Reset,
}

/// Four running validators of the network that a replacement would retire.
struct Network {
    guest: SimulatedGuest,
    originals: Vec<Original>,
    _directory: tempfile::TempDir,
}

/// What a validator ran before the replacement and must run after a rollback.
struct Original {
    slug: &'static str,
    unit: Vec<u8>,
    marker: Option<Vec<u8>>,
    state: (u64, u64),
}

impl Network {
    fn start(marked: bool) -> Result<Self> {
        let directory = super::super::private_custody_test_dir("taira-rollback-");
        let guest = SimulatedGuest::activate(directory.path())?;
        for path in [
            "/data/taira-kusd/var/lib/taira/.public-reset-control-v1",
            super::super::JOURNAL_ROOT,
        ] {
            create_private_directory(&guest.path(path))?;
        }
        let mut network = Self {
            guest,
            originals: Vec::new(),
            _directory: directory,
        };
        for slug in super::super::VALIDATOR_SLUGS {
            network.start_validator(slug, marked)?;
        }
        Ok(network)
    }

    fn start_validator(&mut self, slug: &'static str, marked: bool) -> Result<()> {
        for (role, path, bytes) in self.prior_files(slug) {
            fs::create_dir_all(path.parent().expect("prior file has a parent"))?;
            write_file(&path, &bytes, super::super::artifact_role_policy(role)?.0)?;
        }
        symlink(
            self.release(slug, PRIOR_COMMIT),
            self.service(slug).join("current"),
        )?;
        create_private_directory(&self.service(slug).join(".public-reset-upload-v1"))?;
        create_private_directory(&self.reset_guard(slug))?;
        write_file(
            &self.reset_guard(slug).join("guard.json"),
            json::to_json(&self.host_guard(slug))?.as_bytes(),
            0o600,
        )?;

        let state = self.state(slug);
        create_private_directory(&state)?;
        create_private_directory(state.join(LEDGER).parent().expect("ledger directory"))?;
        write_file(
            &state.join(LEDGER),
            format!("ledger of {slug}").as_bytes(),
            0o600,
        )?;
        let marker = marked
            .then(|| {
                json::to_json(&GeneratedMarkerV1 {
                    schema: GENERATED_MARKER_SCHEMA_V1.to_owned(),
                    kind: "fresh_state".to_owned(),
                    host_slug: slug.to_owned(),
                    inventory_sha256: "7".repeat(64),
                    authorization_nonce: "8".repeat(32),
                    revision: PRIOR_COMMIT.to_owned(),
                    created_at_unix_ms: 1,
                })
                .map(String::into_bytes)
            })
            .transpose()?;
        if let Some(marker) = &marker {
            write_file(&state.join(MARKER), marker, 0o600)?;
        }
        self.guest.boot(&unit_name(slug), &state)?;
        self.originals.push(Original {
            slug,
            unit: fs::read(self.fragment(slug))?,
            marker,
            state: directory_identity(&state)?,
        });
        Ok(())
    }

    fn service(&self, slug: &str) -> PathBuf {
        self.guest.path("/data/taira-kusd/srv/taira").join(slug)
    }

    fn release(&self, slug: &str, commit: &str) -> PathBuf {
        self.service(slug).join("releases").join(commit)
    }

    fn state(&self, slug: &str) -> PathBuf {
        self.guest.path("/data/taira-kusd/var/lib/taira").join(slug)
    }

    fn reset_guard(&self, slug: &str) -> PathBuf {
        self.guest
            .path("/data/taira-kusd/var/lib/taira/.public-reset-control-v1")
            .join(slug)
    }

    fn fragment(&self, slug: &str) -> PathBuf {
        self.guest.path("/etc/systemd/system").join(unit_name(slug))
    }

    fn host_guard(&self, slug: &str) -> HostGuardV1 {
        HostGuardV1 {
            schema: HOST_GUARD_SCHEMA_V1.to_owned(),
            host_slug: slug.to_owned(),
            service_root: text(&self.service(slug)),
            state_root: text(&self.state(slug)),
            trusted_key_sha256: "c".repeat(64),
            dispatcher_path: FIXED_DISPATCHER.to_owned(),
            dispatcher_sha256: "e".repeat(64),
            upload_parent: upload_parent(&text(&self.service(slug))),
        }
    }

    fn unit(&self, slug: &str, description: &str) -> Vec<u8> {
        let current = self.service(slug).join("current");
        format!(
            "[Unit]\nDescription={description}\n\n[Service]\nExecStart={}\n",
            daemon_arguments(&current).join(" ")
        )
        .into_bytes()
    }

    fn prior_files(&self, slug: &str) -> Vec<(&'static str, PathBuf, Vec<u8>)> {
        let release = self.release(slug, PRIOR_COMMIT);
        let genesis = release.join("genesis/genesis.json");
        let previous = previous_genesis_hash();
        let network = iroha_data_model::NetworkId::from_genesis_hash(iroha_crypto::HashOf::<
            iroha_data_model::block::BlockHeader,
        >::from_untyped_unchecked(
            previous
        ));
        let config = format!(
            "[genesis]\nfile = \"{}\"\nexpected_hash = \"{network}\"\n\n\
             [soracloud_runtime.inrou]\nenabled = false\n",
            genesis.display()
        );
        vec![
            (
                "iroha3d",
                release.join("bin/iroha3d_taira"),
                b"prior daemon".to_vec(),
            ),
            (
                "config",
                release.join("config/config.toml"),
                config.into_bytes(),
            ),
            ("genesis", genesis, b"prior genesis".to_vec()),
            (
                "genesis_hash",
                release.join("genesis/genesis.sha256"),
                format!("{previous}\n").into_bytes(),
            ),
            (
                "validator_unit",
                self.fragment(slug),
                self.unit(slug, "Prior validator"),
            ),
        ]
    }

    /// Authorize the replacement of the validators as they run now.
    fn authorize(&self, commit: &str, nonce: &str) -> Result<Replacement> {
        let mut inventory = super::super::sample_inventory_fixture();
        inventory.qualification_scope = super::super::QualificationScopeV1::CoreTestnet;
        inventory.inrou_canary = None;
        inventory.inrou_stage_tree_sha256 = None;
        inventory.deployment_id = format!("taira-public-{}-{nonce}", &commit[..8]);
        nonce.clone_into(&mut inventory.authorization_nonce);
        inventory.previous_genesis_hash = previous_genesis_hash().to_string();
        let sample_commit = std::mem::replace(&mut inventory.revision.commit, commit.to_owned());
        let mut payloads = BTreeMap::new();
        for validator in &mut inventory.validators {
            let slug = validator.slug.clone();
            let sample_release = Path::new(&validator.service_root)
                .join("releases")
                .join(&sample_commit);
            for artifact in &mut validator.artifacts {
                let bytes = if artifact.role == "validator_unit" {
                    self.unit(&slug, "Candidate validator")
                } else {
                    format!("{commit} {} of {slug}", artifact.role).into_bytes()
                };
                let relative = Path::new(&artifact.remote_path).strip_prefix(&sample_release)?;
                artifact.remote_path = text(&self.release(&slug, commit).join(relative));
                artifact.sha256 = sha256_hex(&bytes);
                artifact.size = u64::try_from(bytes.len())?;
                commit.clone_into(&mut artifact.source_commit);
                payloads.insert((slug.clone(), artifact.role.clone()), bytes);
            }
            validator.service_root = text(&self.service(&slug));
            validator.state_root = text(&self.state(&slug));
            validator.reset_guard = text(&self.reset_guard(&slug));
            validator.systemd_unit = unit_name(&slug);
            validator.systemd_unit_sha256 = artifact(&validator.artifacts, "validator_unit")?
                .sha256
                .clone();
            validator.endpoint.upload_guard_sha256 =
                sha256_hex(json::to_json(&self.host_guard(&slug))?.as_bytes());
            validator.initial_state = super::super::ValidatorInitialStateV1::AdmittedRelease(
                super::super::ValidatorAdmittedReleaseV1 {
                    commit: PRIOR_COMMIT.to_owned(),
                    release_root: text(&self.release(&slug, PRIOR_COMMIT)),
                    argv: daemon_arguments(&self.service(&slug).join("current")),
                    artifacts: self
                        .prior_files(&slug)
                        .into_iter()
                        .map(|(role, path, bytes)| {
                            Ok(super::super::OccupiedArtifactV1 {
                                role: role.to_owned(),
                                path: text(&path),
                                sha256: sha256_hex(&bytes),
                                size: u64::try_from(bytes.len())?,
                                mode: super::super::artifact_role_policy(role)?.0,
                                source_commit: PRIOR_COMMIT.to_owned(),
                            })
                        })
                        .collect::<Result<_>>()?,
                    service_state: running_service_state(&self.state(&slug))?,
                },
            );
        }
        let inventory_sha256 = sha256_hex(&super::super::canonical_inventory_bytes(&inventory)?);
        let now = now_unix_ms()?;
        let claims = super::super::AuthorizationClaimsV1 {
            action: "reset_and_deploy".to_owned(),
            qualification_scope: inventory.qualification_scope,
            deployment_id: inventory.deployment_id.clone(),
            inventory_sha256: inventory_sha256.clone(),
            artifact_closure_sha256: inventory.artifact_closure_sha256.clone(),
            runtime_client_config_sha256: inventory.runtime_client_config_sha256.clone(),
            onboarding_token_sha256: inventory.onboarding_token_sha256.clone(),
            validator_client_configs_sha256: inventory.validator_client_configs_sha256.clone(),
            inrou_stage_tree_sha256: None,
            faucet_policy: inventory.faucet_policy.clone(),
            fee_intent: inventory.fee_intent.clone(),
            authorization_nonce: nonce.to_owned(),
            issued_at_unix_ms: now,
            not_before_unix_ms: now,
            expires_at_unix_ms: now + 15 * 60 * 1_000,
            execution_expires_at_unix_ms: now + 60 * 60 * 1_000,
        };
        Ok(Replacement {
            inventory,
            inventory_sha256,
            authorization: AuthorizationEnvelopeV1 {
                schema: "iroha.taira.public-reset.authorization.v1".to_owned(),
                claims,
                signature_hex: "11".repeat(64),
            },
            authorization_sha256: sha256_hex(format!("authorization {nonce}").as_bytes()),
            payloads,
        })
    }

    /// Execute the replacement until `fault` and roll it back.
    fn run(&self, replacement: &Replacement, fault: Fault) -> Result<()> {
        self.run_losing_rollback(replacement, fault, None)
    }

    /// Run or resume a replacement. The connection drops once at the rollback of `lost_rollback`.
    fn run_losing_rollback(
        &self,
        replacement: &Replacement,
        fault: Fault,
        lost_rollback: Option<&'static str>,
    ) -> Result<()> {
        let mut reset = admitted(replacement.inventory.clone());
        replacement
            .inventory_sha256
            .clone_into(&mut reset.inventory_sha256);
        replacement
            .authorization_sha256
            .clone_into(&mut reset.authorization_sha256);
        reset.authorization = replacement.authorization.clone();
        let mut journal =
            DurableJournal::open(&self.guest.path(super::super::JOURNAL_ROOT), &reset)?;
        let mut coordinator = Coordinator {
            network: self,
            replacement,
            fault,
            lost_rollback,
        };
        execute_plan(&replacement.inventory, &mut coordinator, &mut journal)
    }

    /// Differences between the guest and the four original validators.
    fn departures(&self) -> Result<Vec<String>> {
        let mut found = Vec::new();
        for original in &self.originals {
            let slug = original.slug;
            let state = self.state(slug);
            match self.guest.daemon(&unit_name(slug)) {
                None => found.push(format!("{slug} is stopped")),
                Some(daemon) => {
                    let release = self.release(slug, PRIOR_COMMIT);
                    if daemon.executable != release.join("bin/iroha3d_taira") {
                        found.push(format!("{slug} runs {}", daemon.executable.display()));
                    }
                    if daemon.state != original.state
                        || daemon.ledger != format!("ledger of {slug}").as_bytes()
                    {
                        found.push(format!("{slug} runs on a state that is not its own"));
                    }
                }
            }
            if fs::read_link(self.service(slug).join("current"))?
                != self.release(slug, PRIOR_COMMIT)
            {
                found.push(format!("{slug} selects the candidate release"));
            }
            if fs::read(self.fragment(slug))? != original.unit {
                found.push(format!("{slug} has the candidate unit"));
            }
            if directory_identity(&state).ok() != Some(original.state)
                || fs::read(state.join(LEDGER)).ok() != Some(format!("ledger of {slug}").into())
                || fs::read(state.join(MARKER)).ok() != original.marker
            {
                found.push(format!("{slug} has lost its original state"));
            }
        }
        if self
            .guest
            .path("/data/taira-kusd/var/lib/taira-deployment/.reset-owner.json")
            .exists()
        {
            found.push(OWNED.to_owned());
        }
        Ok(found)
    }

    /// Directory of the guest's lease and progress.
    fn coordination(&self, replacement: &Replacement) -> PathBuf {
        let endpoint = &replacement.validator("taira-validator-1").endpoint;
        self.guest
            .path("/data/taira-kusd/var/lib/taira/.public-reset-control-v1/hosts")
            .join(&endpoint.host_identity_sha256)
    }

    fn lifecycle_record(&self, replacement: &Replacement, suffix: &str) -> PathBuf {
        let nonce = &replacement.inventory.authorization_nonce;
        self.guest
            .path("/data/taira-kusd/var/lib/taira-deployment")
            .join(format!("reset-{nonce}-{suffix}.json"))
    }

    fn rolled_back_receipt(&self, replacement: &Replacement) -> PathBuf {
        self.guest
            .path(super::super::JOURNAL_ROOT)
            .join("rolled-back")
            .join(format!("{}.json", replacement.authorization_sha256))
    }
}

struct Replacement {
    inventory: InventoryV1,
    inventory_sha256: String,
    authorization: AuthorizationEnvelopeV1,
    authorization_sha256: String,
    payloads: BTreeMap<(String, String), Vec<u8>>,
}

impl Replacement {
    fn validator(&self, slug: &str) -> &ValidatorV1 {
        self.inventory
            .validators
            .iter()
            .find(|validator| validator.slug == slug)
            .expect("the replacement names every validator")
    }

    /// One request as the dispatcher holds it after it checked the signatures.
    fn admission(&self, slug: &str, action: HostAction, role: &str) -> Result<HostAdmission> {
        let validator = self.validator(slug);
        let mut request = HostRequestV1 {
            schema: HOST_REQUEST_SCHEMA_V1.to_owned(),
            action: action.label().to_owned(),
            recovery_only: false,
            host_slug: slug.to_owned(),
            inventory_base64: String::new(),
            authorization_base64: String::new(),
            authorization_semantic_sha256: self.authorization_sha256.clone(),
            trusted_key_base64: String::new(),
            trusted_key_sha256: "c".repeat(64),
            action_deadline_unix_ms: now_unix_ms()? + 60_000,
            phase_checkpoints: Vec::new(),
            artifact_role: role.to_owned(),
            artifact_sha256: String::new(),
            artifact_size: 0,
            artifact_mode: 0,
            mutation_kind: String::new(),
            mutation_phase: String::new(),
            mutation_idempotency_key: String::new(),
            mutation_operation: String::new(),
            mutation_prepared_base64: String::new(),
            mutation_prepared_sha256: String::new(),
            mutation_transaction_hash: String::new(),
            mutation_evidence_base64: String::new(),
        };
        if !role.is_empty() {
            let artifact = artifact(&validator.artifacts, role)?;
            request.artifact_sha256.clone_from(&artifact.sha256);
            request.artifact_size = artifact.size;
            request.artifact_mode = artifact.mode;
        }
        let (guard, _) = read_private_json::<HostGuardV1>(
            &Path::new(&validator.reset_guard).join("guard.json"),
            "host guard",
        )?;
        Ok(HostAdmission {
            request_sha256: host_request_identity_sha256(&request)?,
            request,
            inventory: self.inventory.clone(),
            inventory_sha256: self.inventory_sha256.clone(),
            authorization: self.authorization.clone(),
            authorization_sha256: self.authorization_sha256.clone(),
            target: HostTarget::Validator(Box::new(validator.clone())),
            guard,
            action_deadline: Instant::now() + Duration::from_secs(60),
            execution_expired: false,
        })
    }

    fn dispatch(&self, slug: &str, action: HostAction) -> Result<HostReceiptV1> {
        dispatch_admitted_host_request(
            &self.admission(slug, action, "")?,
            action,
            &mut std::io::empty(),
        )
    }

    fn upload(&self, slug: &str, role: &str) -> Result<HostReceiptV1> {
        let body = &self.payloads[&(slug.to_owned(), role.to_owned())];
        dispatch_admitted_host_request(
            &self.admission(slug, HostAction::Upload, role)?,
            HostAction::Upload,
            &mut body.as_slice(),
        )
    }
}

/// Coordinator's side of the plan, with direct calls in place of its connection to the guest.
struct Coordinator<'a> {
    network: &'a Network,
    replacement: &'a Replacement,
    fault: Fault,
    lost_rollback: Option<&'static str>,
}

impl Coordinator<'_> {
    fn fail(&self) -> Result<()> {
        Err(eyre!("{FAULT} at {:?}", self.fault))
    }

    fn stage(&self, slug: &str) -> Result<()> {
        for artifact in &self.replacement.validator(slug).artifacts {
            self.replacement.upload(slug, &artifact.role)?;
            if matches!(self.fault, Fault::Stage) && slug == "taira-validator-2" {
                return self.fail();
            }
        }
        self.replacement.dispatch(slug, HostAction::Stage)?;
        Ok(())
    }

    /// Run the first part of `action` and leave what a dispatcher killed at this point leaves.
    fn die_during(&self, slug: &str, action: HostAction) -> Result<()> {
        let admitted = self.replacement.admission(slug, action, "")?;
        let mut progress = load_or_create_host_progress(&admitted)?;
        prepare_host_progress(&admitted, action, &mut progress)?;
        if action == HostAction::Install {
            install_release(&admitted)?;
        } else {
            let state = self.network.state(slug);
            let rollback = rollback_nonce_root(&admitted)?;
            ensure_state_move_intent(&rollback, &state, &admitted)?;
            rename_noreplace(&state, &rollback.join("state"))?;
        }
        self.fail()
    }
}

impl ResetTransport for Coordinator<'_> {
    fn validator_step(
        &mut self,
        _inventory: &InventoryV1,
        validator: &ValidatorV1,
        step: ExecutionStep,
        _timeout_secs: u64,
    ) -> Result<()> {
        let slug = validator.slug.as_str();
        let faulty = slug == "taira-validator-2";
        let action = match (step, self.fault) {
            (ExecutionStep::Stage, Fault::Upload) => return self.fail(),
            (ExecutionStep::Stage, _) => return self.stage(slug),
            (ExecutionStep::Stop, Fault::Stop) if faulty => return self.fail(),
            (ExecutionStep::Install, Fault::Install) if faulty => {
                return self.die_during(slug, HostAction::Install);
            }
            (ExecutionStep::Reset, Fault::Reset) if faulty => {
                return self.die_during(slug, HostAction::Reset);
            }
            (ExecutionStep::Preflight, _) => HostAction::Preflight,
            (ExecutionStep::Stop, _) => HostAction::Stop,
            (ExecutionStep::Install, _) => HostAction::Install,
            (ExecutionStep::Reset, _) => HostAction::Reset,
            _ => {
                return Err(eyre!(
                    "the replacement passed its fault at {:?}",
                    self.fault
                ));
            }
        };
        self.replacement.dispatch(slug, action)?;
        Ok(())
    }

    fn cohort_step(
        &mut self,
        _inventory: &InventoryV1,
        _step: ExecutionStep,
        _timeout_secs: u64,
    ) -> Result<()> {
        Err(eyre!(
            "the replacement passed its fault at {:?}",
            self.fault
        ))
    }

    fn edge_step(
        &mut self,
        _inventory: &InventoryV1,
        step: ExecutionStep,
        _timeout_secs: u64,
    ) -> Result<()> {
        ensure!(
            step == ExecutionStep::Preflight,
            "the replacement passed its fault at {:?}",
            self.fault
        );
        Ok(())
    }

    fn rollback_validator(
        &mut self,
        _inventory: &InventoryV1,
        validator: &ValidatorV1,
        _timeout_secs: u64,
    ) -> Result<()> {
        if self.lost_rollback == Some(validator.slug.as_str()) {
            return Err(eyre!("{FAULT}: the connection dropped during the rollback"));
        }
        self.replacement
            .dispatch(&validator.slug, HostAction::Rollback)?;
        Ok(())
    }

    fn rollback_edge(&mut self, _inventory: &InventoryV1, _timeout_secs: u64) -> Result<()> {
        Err(eyre!("no fault of these tests touches the edge"))
    }
}

/// Signed service state of a predecessor that runs on the state root `state`.
fn running_service_state(state: &Path) -> Result<PriorValidatorServiceStateV1> {
    let (device, inode) = directory_identity(state)?;
    Ok(PriorValidatorServiceStateV1::Running(
        super::super::ValidatorStateIdentityV1 { device, inode },
    ))
}

fn previous_genesis_hash() -> Hash {
    Hash::new(b"previous Taira genesis")
}

fn unit_name(slug: &str) -> String {
    format!(
        "{}.service",
        slug.replacen("taira-validator-", "taira-kusd-validator-", 1)
    )
}

fn daemon_arguments(current: &Path) -> Vec<String> {
    vec![
        text(&current.join("bin/iroha3d_taira")),
        "--config".to_owned(),
        text(&current.join("config/config.toml")),
        "--sora".to_owned(),
    ]
}

fn text(path: &Path) -> String {
    path.to_str().expect("fixture path is UTF-8").to_owned()
}

fn directory_identity(path: &Path) -> Result<(u64, u64)> {
    let metadata = fs::symlink_metadata(path)?;
    Ok((metadata.dev(), metadata.ino()))
}

fn create_private_directory(path: &Path) -> Result<()> {
    fs::create_dir_all(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

fn write_file(path: &Path, bytes: &[u8], mode: u16) -> Result<()> {
    fs::write(path, bytes)?;
    fs::set_permissions(path, fs::Permissions::from_mode(u32::from(mode)))?;
    Ok(())
}

/// Fail a replacement of marked, running validators and require all of them back.
fn require_complete_rollback(fault: Fault) -> Result<()> {
    let network = Network::start(true)?;
    let replacement = network.authorize(&"5".repeat(40), &"a".repeat(32))?;
    let failure = format!(
        "{:#}",
        network
            .run(&replacement, fault)
            .expect_err("the replacement fails at its fault")
    );
    let mut problems = network.departures()?;
    if !failure.contains(FAULT) || !failure.contains("touched hosts were rolled back") {
        problems.push(failure);
    }
    if !network.rolled_back_receipt(&replacement).exists() {
        problems.push("the journal has no rolled-back receipt".to_owned());
    }
    assert!(
        problems.is_empty(),
        "after a failure at {fault:?}:\n{}",
        problems.join("\n")
    );
    Ok(())
}

#[test]
fn a_replacement_whose_first_upload_is_lost_leaves_every_validator_as_it_ran() -> Result<()> {
    require_complete_rollback(Fault::Upload)
}

#[test]
fn a_replacement_that_fails_at_stage_leaves_every_validator_as_it_ran() -> Result<()> {
    require_complete_rollback(Fault::Stage)
}

#[test]
fn a_replacement_that_fails_at_stop_restores_every_validator() -> Result<()> {
    require_complete_rollback(Fault::Stop)
}

#[test]
fn a_replacement_that_fails_at_install_restores_every_validator() -> Result<()> {
    require_complete_rollback(Fault::Install)
}

#[test]
fn a_replacement_that_fails_during_reset_restores_every_validator() -> Result<()> {
    require_complete_rollback(Fault::Reset)
}

/// Fail a replacement and require that the next one gets as far as its own fault.
fn require_next_replacement(fault: Fault) -> Result<()> {
    let network = Network::start(true)?;
    let first = network.authorize(&"5".repeat(40), &"a".repeat(32))?;
    let failure = network
        .run(&first, fault)
        .expect_err("the first replacement fails at its fault");
    assert!(format!("{failure:#}").contains(FAULT), "{failure:#}");
    // An unfinished journal would keep the coordinator from the next replacement.
    assert!(network.rolled_back_receipt(&first).exists(), "{failure:#}");
    assert_eq!(
        network.departures()?,
        Vec::<String>::new(),
        "after a failure at {fault:?}"
    );
    require_free_guest(&network)
}

/// Another replacement inside the same signed window gets as far as its own fault in Reset.
fn require_free_guest(network: &Network) -> Result<()> {
    let next = network.authorize(&"6".repeat(40), &"b".repeat(32))?;
    let failure = format!(
        "{:#}",
        network
            .run(&next, Fault::Reset)
            .expect_err("the next replacement fails at its fault")
    );
    assert!(
        failure.contains(FAULT) && failure.contains("touched hosts were rolled back"),
        "the next replacement stopped early: {failure}"
    );
    assert_eq!(network.departures()?, Vec::<String>::new());
    Ok(())
}

#[test]
fn the_next_replacement_can_start_after_a_lost_first_upload() -> Result<()> {
    require_next_replacement(Fault::Upload)
}

/// A rollback that needed a second attempt is as complete as one that did not.
#[test]
fn the_next_replacement_can_start_after_a_resumed_rollback() -> Result<()> {
    let network = Network::start(true)?;
    let first = network.authorize(&"5".repeat(40), &"a".repeat(32))?;
    let failure = network
        .run_losing_rollback(&first, Fault::Stop, Some("taira-validator-2"))
        .expect_err("the first replacement and its rollback fail");
    let failure = format!("{failure:#}");
    assert!(failure.contains("rollback remains resumable"), "{failure}");
    assert!(!network.rolled_back_receipt(&first).exists());
    let resumed = network
        .run(&first, Fault::Stop)
        .expect_err("a completed rollback is not a completed replacement");
    let resumed = format!("{resumed:#}");
    assert!(resumed.contains("rollback completed"), "{resumed}");
    assert!(
        fs::read_to_string(network.rolled_back_receipt(&first))?
            .contains("phase=rollback;target=taira-validator-2;")
    );
    assert_eq!(network.departures()?, Vec::<String>::new());
    require_free_guest(&network)
}

#[test]
fn the_next_replacement_can_start_after_a_failure_at_stage() -> Result<()> {
    require_next_replacement(Fault::Stage)
}

#[test]
fn the_next_replacement_can_start_after_a_failure_at_stop() -> Result<()> {
    require_next_replacement(Fault::Stop)
}

#[test]
fn the_next_replacement_can_start_after_a_failure_at_install() -> Result<()> {
    require_next_replacement(Fault::Install)
}

#[test]
fn the_next_replacement_can_start_after_a_failure_during_reset() -> Result<()> {
    require_next_replacement(Fault::Reset)
}

/// The journal alone does not release the guest: the guest's own receipts must agree with it.
#[test]
fn the_guest_stays_reserved_without_its_own_rollback_receipt() -> Result<()> {
    let network = Network::start(true)?;
    let first = network.authorize(&"5".repeat(40), &"a".repeat(32))?;
    let failure = network
        .run(&first, Fault::Stop)
        .expect_err("the first replacement fails at its fault");
    assert!(format!("{failure:#}").contains(FAULT), "{failure:#}");
    let receipt = network
        .reset_guard("taira-validator-4")
        .join("receipts")
        .join("a".repeat(32))
        .join("rollback.json");
    let original = fs::read(&receipt)?;
    let foreign = String::from_utf8(original.clone())?.replace(&"a".repeat(32), &"c".repeat(32));
    let next = network.authorize(&"6".repeat(40), &"b".repeat(32))?;
    for (bytes, refusal) in [
        (None, "another authorization owns a nonterminal host"),
        (Some(foreign.as_bytes()), "not bound to its exact lease"),
    ] {
        fs::remove_file(&receipt)?;
        if let Some(bytes) = bytes {
            write_file(&receipt, bytes, 0o600)?;
        }
        let error = next
            .upload("taira-validator-1", "iroha3d")
            .expect_err("the first replacement still holds the guest");
        assert!(format!("{error:#}").contains(refusal), "{error:#}");
        write_file(&receipt, &original, 0o600)?;
    }
    next.upload("taira-validator-1", "iroha3d")?;
    assert_eq!(network.departures()?, vec![OWNED.to_owned()]);
    Ok(())
}

/// The coordinator repeats a rollback whose answer it did not receive.
#[test]
fn a_repeated_rollback_of_an_untouched_validator_is_idempotent() -> Result<()> {
    let network = Network::start(false)?;
    let replacement = network.authorize(&"5".repeat(40), &"a".repeat(32))?;
    replacement.upload("taira-validator-1", "iroha3d")?;
    let first = replacement.dispatch("taira-validator-4", HostAction::Rollback)?;
    let second = replacement.dispatch("taira-validator-4", HostAction::Rollback)?;
    assert_eq!(first.detail, second.detail);
    assert!(second.idempotent);
    assert_eq!(network.departures()?, Vec::<String>::new());
    Ok(())
}

/// A state root that is not the signed one never costs its validator the running service.
#[test]
fn a_substituted_state_is_refused_before_the_validator_is_stopped() -> Result<()> {
    let network = Network::start(true)?;
    let slug = "taira-validator-1";
    let replacement = network.authorize(&"5".repeat(40), &"a".repeat(32))?;
    for validator in super::super::VALIDATOR_SLUGS {
        for artifact in &replacement.validator(validator).artifacts {
            replacement.upload(validator, &artifact.role)?;
        }
        replacement.dispatch(validator, HostAction::Stage)?;
    }
    let state = network.state(slug);
    let original = network
        .guest
        .path("/data/taira-kusd/var/lib/taira/original-state");
    fs::rename(&state, &original)?;
    create_private_directory(state.join(LEDGER).parent().expect("ledger directory"))?;
    create_private_directory(&state)?;
    for name in [LEDGER, MARKER] {
        fs::copy(original.join(name), state.join(name))?;
    }

    let mut refusals = Vec::new();
    for action in [HostAction::Stop, HostAction::Rollback] {
        match replacement.dispatch(slug, action) {
            Ok(_) => refusals.push(format!("{} was accepted", action.label())),
            Err(error) => {
                let error = format!("{error:#}");
                if !error.contains("signed directory identity") {
                    refusals.push(format!("{} failed otherwise: {error}", action.label()));
                }
            }
        }
        if network.guest.daemon(&unit_name(slug)).is_none() {
            refusals.push(format!("{} stopped the validator", action.label()));
        }
    }
    assert!(refusals.is_empty(), "{}", refusals.join("\n"));

    fs::remove_dir_all(&state)?;
    fs::rename(&original, &state)?;
    replacement.dispatch(slug, HostAction::Rollback)?;
    for untouched in [
        "taira-validator-4",
        "taira-validator-3",
        "taira-validator-2",
    ] {
        replacement.dispatch(untouched, HostAction::Rollback)?;
    }
    assert_eq!(network.departures()?, Vec::<String>::new());
    Ok(())
}

/// A guest that another replacement still holds refuses the next one before anything is touched.
#[test]
fn a_held_guest_refuses_the_next_replacement_at_preflight() -> Result<()> {
    let network = Network::start(true)?;
    let first = network.authorize(&"5".repeat(40), &"a".repeat(32))?;
    first.upload("taira-validator-1", "iroha3d")?;
    let coordination = network.coordination(&first);
    let refused = |commit: char, nonce: char, refusal: &str| -> Result<()> {
        let next = network.authorize(
            &String::from(commit).repeat(40),
            &String::from(nonce).repeat(32),
        )?;
        let before = fs::read(coordination.join("lease.json")).ok();
        let failure = format!(
            "{:#}",
            network
                .run(&next, Fault::Reset)
                .expect_err("the first replacement still holds the guest")
        );
        assert!(
            failure.contains("preflight failed") && failure.contains(refusal),
            "{failure}"
        );
        let (receipt, _) = read_private_json::<json::Value>(
            &network.rolled_back_receipt(&next),
            "receipt of the refused replacement",
        )?;
        assert_eq!(
            receipt.get("touched_validators"),
            Some(&json::Value::Array(Vec::new())),
            "the refused replacement counts a validator as touched"
        );
        assert_eq!(fs::read(coordination.join("lease.json")).ok(), before);
        assert_eq!(network.departures()?, vec![OWNED.to_owned()]);
        Ok(())
    };
    refused('6', 'b', "another authorization owns a nonterminal host")?;

    // Progress without its lease and an owner without either are refused as well.
    let held = network.guest.path("/data/taira-kusd/var/lib/taira/held");
    create_private_directory(&held)?;
    fs::rename(coordination.join("lease.json"), held.join("lease.json"))?;
    refused('7', 'c', "host progress without lease must be absent")?;
    fs::rename(
        coordination.join("progress.json"),
        held.join("progress.json"),
    )?;
    refused(
        '8',
        'd',
        "deployment lifecycle is owned by another operation",
    )?;
    for name in ["lease.json", "progress.json"] {
        fs::rename(held.join(name), coordination.join(name))?;
    }

    first.dispatch("taira-validator-1", HostAction::Preflight)?;
    first.dispatch("taira-validator-1", HostAction::Rollback)?;
    assert_eq!(network.departures()?, Vec::<String>::new());
    Ok(())
}

/// A dispatcher that dies while it archives the previous operation does not hold the guest.
#[test]
fn an_interrupted_release_of_the_previous_lease_can_be_repeated() -> Result<()> {
    let network = Network::start(true)?;
    let first = network.authorize(&"5".repeat(40), &"a".repeat(32))?;
    assert!(
        network.run(&first, Fault::Stop).is_err(),
        "the first replacement fails at its fault"
    );
    let coordination = network.coordination(&first);
    let archive = coordination.join("expired-leases");
    ensure_root_private_directory(&archive)?;
    let (lease, _) =
        read_private_json::<HostLeaseV1>(&coordination.join("lease.json"), "host lease")?;
    archive_expired_host_progress(&coordination, &archive, &lease)?;
    assert!(!coordination.join("progress.json").exists());
    require_free_guest(&network)
}

/// The rollback of a lost first upload closes the operation: a late upload cannot reopen it.
#[test]
fn an_upload_that_arrives_after_its_rollback_is_refused() -> Result<()> {
    let network = Network::start(true)?;
    let first = network.authorize(&"5".repeat(40), &"a".repeat(32))?;
    assert!(
        network.run(&first, Fault::Upload).is_err(),
        "the first replacement loses its first upload"
    );
    let error = first
        .upload("taira-validator-1", "iroha3d")
        .expect_err("the operation has ended");
    assert!(
        format!("{error:#}").contains("terminal deployment lifecycle rejects this action"),
        "{error:#}"
    );
    assert_eq!(network.departures()?, Vec::<String>::new());
    // The lease of the closed operation is the next one's predecessor, also if that one loses
    // its first upload too.
    let next = network.authorize(&"6".repeat(40), &"b".repeat(32))?;
    assert!(
        network.run(&next, Fault::Upload).is_err(),
        "the next replacement loses its first upload"
    );
    assert!(network.rolled_back_receipt(&next).exists());
    assert_eq!(network.departures()?, Vec::<String>::new());
    Ok(())
}

/// A dispatcher that dies between its lease, its owner and its intent has not started anything.
#[test]
fn a_rollback_closes_an_operation_that_died_before_its_intent() -> Result<()> {
    for expired in [false, true] {
        for records in ["lease", "owner"] {
            let network = Network::start(true)?;
            let first = network.authorize(&"5".repeat(40), &"a".repeat(32))?;
            let upload = first.admission("taira-validator-1", HostAction::Upload, "iroha3d")?;
            ensure_host_lease(&upload, HostAction::Upload)?;
            if records == "owner" {
                drop(deployment_lifecycle::acquire(&upload, HostAction::Upload)?);
                fs::remove_file(network.lifecycle_record(&first, "intent"))?;
            }
            let mut rollback = first.admission("taira-validator-1", HostAction::Rollback, "")?;
            rollback.execution_expired = expired;
            dispatch_admitted_host_request(&rollback, HostAction::Rollback, &mut std::io::empty())
                .wrap_err_with(|| format!("{records}, expired: {expired}"))?;
            assert!(network.lifecycle_record(&first, "restored").exists());
            assert_eq!(network.departures()?, Vec::<String>::new());
        }
    }
    Ok(())
}

/// The intent of a manager operation is durable before `systemd-run` is asked. A retry after a cut
/// between the two submits it once, and a retry after its success does not submit it again.
#[test]
fn a_retry_submits_a_recorded_manager_operation_that_never_reached_systemd() -> Result<()> {
    let network = Network::start(true)?;
    let slug = "taira-validator-1";
    let unit = unit_name(slug);
    let first = network.authorize(&"5".repeat(40), &"a".repeat(32))?;
    let admitted = first.admission(slug, HostAction::Stop, "")?;
    let (intent, created) = ensure_manager_intent(&admitted, "stop", "stop", &unit)?;
    assert!(created && network.guest.daemon(&unit).is_some());
    assert_eq!(
        inspect_manager_operation(&intent, admitted.action_deadline)?,
        ManagerOperationEvidence::Absent
    );
    for _ in 0..2 {
        // The simulated manager refuses a second submission of the same operation.
        run_durable_manager_operation(&admitted, "stop", "stop", &unit)?;
        assert!(network.guest.daemon(&unit).is_none());
    }
    assert_eq!(
        inspect_manager_operation(&intent, admitted.action_deadline)?,
        ManagerOperationEvidence::Applied
    );
    Ok(())
}

/// Only an operation without any trace, on a guest that is still its predecessor, needs no
/// retained lease for its rollback. A refusal records nothing.
#[test]
fn a_started_operation_needs_its_own_lease_for_its_rollback() -> Result<()> {
    let network = Network::start(true)?;
    let slug = "taira-validator-1";
    let first = network.authorize(&"5".repeat(40), &"a".repeat(32))?;
    let coordination = network.coordination(&first);
    let require_refusal = |refusal: &str| -> Result<()> {
        let error = first
            .dispatch(slug, HostAction::Rollback)
            .expect_err("the rollback has no proof");
        assert!(
            format!("{error:#}").contains(refusal),
            "{refusal}: {error:#}"
        );
        assert!(!coordination.join("lease.json").exists(), "{refusal}");
        assert!(!network.lifecycle_record(&first, "intent").exists() || refusal.contains("lease"));
        Ok(())
    };

    // A validator that is not the signed predecessor.
    let state = network.state("taira-validator-3");
    let original = network
        .guest
        .path("/data/taira-kusd/var/lib/taira/original-state");
    fs::rename(&state, &original)?;
    create_private_directory(&state)?;
    require_refusal("signed directory identity")?;
    fs::remove_dir(&state)?;
    fs::rename(&original, &state)?;

    // Traces of this operation on any validator, or progress without a lease.
    let service = network.service("taira-validator-2");
    let guard = network.reset_guard("taira-validator-4");
    for trace in [
        guard.join("receipts").join("a".repeat(32)),
        guard.join("rollback").join("a".repeat(32)),
        service.join(".public-reset-upload-v1").join("a".repeat(32)),
    ] {
        create_private_directory(&trace)?;
        require_refusal("trace of an unstarted operation must be absent")?;
        fs::remove_dir(&trace)?;
    }
    let archived = coordination
        .join("expired-leases")
        .join(format!("{}.progress.json", first.authorization_sha256));
    create_private_directory(archived.parent().expect("archive directory"))?;
    write_file(&archived, b"{}", 0o600)?;
    require_refusal("archived progress of an unstarted operation must be absent")?;
    fs::remove_file(&archived)?;
    let progress = coordination.join("progress.json");
    write_file(&progress, b"{}", 0o600)?;
    require_refusal("progress of an unstarted operation must be absent")?;
    fs::remove_file(&progress)?;

    // The intent of an upload that did arrive.
    first.upload(slug, "iroha3d")?;
    let lease = fs::read(coordination.join("lease.json"))?;
    fs::remove_file(coordination.join("lease.json"))?;
    require_refusal("requires an already-acquired matching host lease")?;
    write_file(&coordination.join("lease.json"), &lease, 0o600)?;
    first.dispatch(slug, HostAction::Rollback)?;
    assert_eq!(network.departures()?, Vec::<String>::new());
    Ok(())
}

/// The state move signs off only the directory that the inventory names. A directory that takes
/// its place after the stop is neither archived as the original nor recorded.
#[test]
fn a_state_that_is_substituted_after_the_stop_is_never_moved() -> Result<()> {
    let network = Network::start(true)?;
    let slug = "taira-validator-1";
    let replacement = network.authorize(&"5".repeat(40), &"a".repeat(32))?;
    for validator in super::super::VALIDATOR_SLUGS {
        for artifact in &replacement.validator(validator).artifacts {
            replacement.upload(validator, &artifact.role)?;
        }
        replacement.dispatch(validator, HostAction::Stage)?;
    }
    for action in [HostAction::Stop, HostAction::Install] {
        for validator in super::super::VALIDATOR_SLUGS {
            replacement.dispatch(validator, action)?;
        }
    }
    let state = network.state(slug);
    let original = network
        .guest
        .path("/data/taira-kusd/var/lib/taira/original-state");
    fs::rename(&state, &original)?;
    create_private_directory(state.join(LEDGER).parent().expect("ledger directory"))?;
    create_private_directory(&state)?;
    for name in [LEDGER, MARKER] {
        fs::copy(original.join(name), state.join(name))?;
    }
    let substitute = directory_identity(&state)?;

    let rollback = network
        .reset_guard(slug)
        .join("rollback")
        .join("a".repeat(32));
    let error = replacement
        .dispatch(slug, HostAction::Reset)
        .expect_err("the substituted state is not the signed one");
    assert!(
        format!("{error:#}").contains("signed directory identity"),
        "{error:#}"
    );
    assert_eq!(directory_identity(&state)?, substitute);
    assert!(!rollback.join("state").exists());
    assert!(!rollback.join("state-move.intent.json").exists());

    fs::remove_dir_all(&state)?;
    fs::rename(&original, &state)?;
    for validator in super::super::VALIDATOR_SLUGS.into_iter().rev() {
        replacement.dispatch(validator, HostAction::Rollback)?;
    }
    assert_eq!(network.departures()?, Vec::<String>::new());
    Ok(())
}

/// A recorded identity does not replace the signed one.
#[test]
fn a_recorded_state_identity_must_be_the_signed_one() -> Result<()> {
    let network = Network::start(true)?;
    let slug = "taira-validator-1";
    let replacement = network.authorize(&"5".repeat(40), &"a".repeat(32))?;
    let admitted = replacement.admission(slug, HostAction::Reset, "")?;
    let rollback = rollback_nonce_root(&admitted)?;
    let (device, inode) = directory_identity(&network.state(slug))?;
    for (prior_inode, accepted) in [(inode, true), (inode + 1, false)] {
        let intent = StateMoveIntentV1 {
            schema: STATE_MOVE_INTENT_SCHEMA_V1.to_owned(),
            host_slug: slug.to_owned(),
            inventory_sha256: replacement.inventory_sha256.clone(),
            authorization_nonce: "a".repeat(32),
            state_root: text(&network.state(slug)),
            prior_device: device,
            prior_inode,
        };
        write_file(
            &rollback.join("state-move.intent.json"),
            json::to_json(&intent)?.as_bytes(),
            0o600,
        )?;
        let loaded = load_state_move_intent(&rollback, &admitted);
        assert_eq!(loaded.is_ok(), accepted, "inode {prior_inode} of {inode}");
        if let Err(error) = loaded {
            assert!(
                format!("{error:#}").contains("signed directory identity"),
                "{error:#}"
            );
        }
    }
    Ok(())
}

/// A directory that takes the place of the retained state while it moves back is refused before
/// the caller starts the validator on it.
#[test]
fn a_retained_state_that_is_substituted_during_its_restore_is_refused() -> Result<()> {
    let network = Network::start(true)?;
    let slug = "taira-validator-1";
    let replacement = network.authorize(&"5".repeat(40), &"a".repeat(32))?;
    let admitted = replacement.admission(slug, HostAction::Rollback, "")?;
    let state = network.state(slug);
    let rollback = rollback_nonce_root(&admitted)?;
    let intent = ensure_state_move_intent(&rollback, &state, &admitted)?;
    let previous = rollback.join("state");
    rename_noreplace(&state, &previous)?;
    let kept = rollback.join("kept");
    let error = restore_retained_state(&previous, &state, &intent, |source, destination| {
        fs::rename(source, &kept)?;
        create_private_directory(source)?;
        rename_noreplace(source, destination)
    })
    .expect_err("another directory arrived");
    assert!(
        format!("{error:#}").contains("does not match the durable pre-reset identity"),
        "{error:#}"
    );
    fs::remove_dir(&state)?;
    rename_noreplace(&kept, &previous)?;
    restore_retained_state(&previous, &state, &intent, rename_noreplace)?;
    assert_eq!(directory_identity(&state)?, network.originals[0].state);
    Ok(())
}
