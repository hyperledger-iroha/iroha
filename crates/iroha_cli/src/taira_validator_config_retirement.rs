//! Exact configuration migrations for the root-owned routine Taira updater.
//!
//! The operator may provision `/data/taira-kusd/srv/taira/ram-lfe-programs.toml`, the complete
//! `torii.ram_lfe` table.
//! Preparation retains one copy beside each original config, so later checks reproduce the exact
//! projection without reading the provisioned file again.
//!
//! Preparation never replaces a live config. Each stopped install is one atomic sibling rename;
//! a retained original permits explicit pre-start recovery after a partial cohort install. A
//! start-intent permanently closes restore authority. No legacy node schema is reintroduced.

use super::*;
#[cfg(any(target_os = "linux", test))]
use crate::taira_config_retirement_evidence::LIMIT;
#[cfg(target_os = "linux")]
use crate::taira_config_retirement_evidence::{
    PREFIX, exact_fields, field, rows, same_renamed_file, stamp_value, text, validate_receipt,
    validate_retirement_records,
};
#[cfg(any(target_os = "linux", test))]
use zeroize::Zeroizing;

#[cfg(target_os = "linux")]
const PREPARED: &str = "config-retirement-prepared.json";
#[cfg(target_os = "linux")]
const INSTALLED: &str = "config-retirement-installed.json";
#[cfg(target_os = "linux")]
const RESTORED: &str = "config-retirement-restored.json";
/// Optional root-private resolver table: one `programs` array and nothing else.
#[cfg(target_os = "linux")]
const RAM_LFE_PROGRAMS: &str = "/data/taira-kusd/srv/taira/ram-lfe-programs.toml";

/// Native configuration retirement without loading client credentials.
#[derive(Debug, clap::Args)]
pub struct RetireValidatorConfig {
    /// Prepare private siblings, install while stopped, or restore before any startup intent.
    #[arg(long, value_enum)]
    action: Action,
    /// Inherited bounded root-private request descriptor owned by the live updater.
    #[arg(long, value_parser = clap::value_parser!(u32).range(3..=65535))]
    request_fd: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
enum Action {
    Prepare,
    Install,
    Restore,
}

#[cfg(target_os = "linux")]
#[derive(JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Request {
    schema: String,
    operation_directory: String,
    owner: maintenance::MaintenanceOwner,
}

impl RetireValidatorConfig {
    /// Execute with inherited updater custody and emit only the retained public receipt.
    #[cfg_attr(
        not(target_os = "linux"),
        expect(
            clippy::unused_self,
            reason = "Linux custody uses the receiver; unsupported platforms preserve the same rejecting interface"
        )
    )]
    pub(crate) fn run_without_client_config(&self, mut output: impl Write) -> Result<()> {
        #[cfg(target_os = "linux")]
        {
            ensure!(
                rustix::process::geteuid().as_raw() == 0,
                "config retirement requires root"
            );
            let bytes = crate::client_config::read_inherited_private_file(
                self.request_fd,
                16384,
                "config retirement request",
            )?;
            let request: Request = json::from_slice(&bytes)?;
            ensure!(
                current_request_schema(&request.schema),
                "config retirement request schema differs"
            );
            let request = maintenance::MaintenanceRequest {
                schema: "taira.stopped-owner-maintenance.request.v1".into(),
                operation_directory: request.operation_directory,
                owner: request.owner,
            };
            let receipt = run(self.action, &request)?;
            output.write_all(&json::to_vec(&receipt)?)?;
            output.write_all(b"\n")?;
            Ok(())
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = &mut output;
            Err(eyre!("config retirement requires Linux"))
        }
    }
}

#[cfg(any(target_os = "linux", test))]
fn current_request_schema(value: &str) -> bool {
    value == "taira.validator-config-retirement.request.v2"
}

/// Move only the two exact retained non-provider profiles to five GiB of Kura.
/// The WSV and SoraFS shares in bytes and any explicit Kura cap stay unchanged.
#[cfg(any(target_os = "linux", test))]
fn expand_base_storage(table: &mut toml::Table) -> Result<bool> {
    use iroha_config::parameters::defaults::taira;
    use iroha_torii_shared::{TAIRA_CHAIN_DISCRIMINANT, TAIRA_CHAIN_ID};

    let bytes = |section: &toml::Table, key: &str| {
        section
            .get(key)
            .and_then(toml::Value::as_integer)
            .and_then(|value| u64::try_from(value).ok())
    };
    let Some(provider) = table
        .get("sorafs")
        .and_then(|value| value.get("storage"))
        .and_then(toml::Value::as_table)
    else {
        return Ok(false);
    };
    if table.get("chain").and_then(toml::Value::as_str) != Some(TAIRA_CHAIN_ID)
        || table
            .get("chain_discriminant")
            .and_then(toml::Value::as_integer)
            != Some(i64::from(TAIRA_CHAIN_DISCRIMINANT))
        || provider.get("enabled").and_then(toml::Value::as_bool) != Some(false)
        || bytes(provider, "max_capacity_bytes") != Some(taira::SORAFS_STORAGE_CAP_BYTES)
    {
        return Ok(false);
    }
    let Some(storage) = table
        .get_mut("nexus")
        .and_then(|value| value.get_mut("storage"))
        .and_then(toml::Value::as_table_mut)
    else {
        return Ok(false);
    };
    if bytes(storage, "max_wsv_memory_bytes") != Some(taira::NEXUS_MAX_WSV_MEMORY_BYTES) {
        return Ok(false);
    }
    let original = match bytes(storage, "local_budget_bytes") {
        Some(taira::ORIGINAL_NEXUS_STORAGE_BUDGET_BYTES) => [
            taira::ORIGINAL_NEXUS_KURA_BLOCKS_BPS,
            taira::ORIGINAL_NEXUS_WSV_SNAPSHOTS_BPS,
            taira::ORIGINAL_NEXUS_SORAFS_BPS,
        ],
        Some(taira::EXPANDED_NEXUS_STORAGE_BUDGET_BYTES) => [
            taira::EXPANDED_NEXUS_KURA_BLOCKS_BPS,
            taira::EXPANDED_NEXUS_WSV_SNAPSHOTS_BPS,
            taira::EXPANDED_NEXUS_SORAFS_BPS,
        ],
        _ => return Ok(false),
    };
    let Some(weights) = storage
        .get_mut("disk_budget_weights")
        .and_then(toml::Value::as_table_mut)
    else {
        return Ok(false);
    };
    let changes = [
        ("kura_blocks_bps", taira::RETAINED_KURA_BPS),
        ("wsv_snapshots_bps", taira::RETAINED_WSV_BPS),
        ("sorafs_bps", taira::RETAINED_SORAFS_BPS),
    ];
    if weights.len() != changes.len()
        || changes.iter().zip(original).any(|(&(key, _), expected)| {
            weights.get(key).and_then(toml::Value::as_integer) != Some(i64::from(expected))
        })
    {
        return Ok(false);
    }
    let budget = i64::try_from(taira::RETAINED_STORAGE_BYTES)?;
    for (key, expanded) in changes {
        weights.insert(key.into(), toml::Value::Integer(i64::from(expanded)));
    }
    storage.insert("local_budget_bytes".into(), toml::Value::Integer(budget));
    Ok(true)
}

/// Select the complete provisioned resolver table. An empty program list removes it.
#[cfg(any(target_os = "linux", test))]
fn select_ram_lfe(config: &mut toml::Table, input: &[u8]) -> Result<bool> {
    ensure!(
        !input.is_empty() && input.len() as u64 <= LIMIT,
        "RAM-LFE program input bound differs"
    );
    let mut selected: toml::Table = toml::from_str(
        std::str::from_utf8(input).map_err(|_| eyre!("RAM-LFE program input is not UTF-8"))?,
    )
    .map_err(|_| eyre!("RAM-LFE program input is not TOML"))?;
    let result = (|| {
        let programs = match selected.get("programs").and_then(toml::Value::as_array) {
            Some(programs) if selected.len() == 1 => programs,
            _ => {
                return Err(eyre!(
                    "RAM-LFE program input requires only a programs array"
                ));
            }
        };
        ensure!(
            programs.iter().all(toml::Value::is_table),
            "RAM-LFE program input entry is not a table"
        );
        let vacant = programs.is_empty();
        let torii = config
            .get_mut("torii")
            .and_then(toml::Value::as_table_mut)
            .ok_or_else(|| eyre!("validator config lacks a torii table"))?;
        let unchanged = match torii.get("ram_lfe") {
            Some(current) => !vacant && current.as_table() == Some(&selected),
            None => vacant,
        };
        if unchanged {
            return Ok(false);
        }
        let previous = if vacant {
            torii.remove("ram_lfe")
        } else {
            torii.insert(
                "ram_lfe".into(),
                toml::Value::Table(std::mem::take(&mut selected)),
            )
        };
        if let Some(value) = previous {
            let mut replaced = toml::Table::new();
            replaced.insert("replaced".into(), value);
            crate::soracloud::zeroize_taira_toml_table(&mut replaced);
        }
        Ok(true)
    })();
    crate::soracloud::zeroize_taira_toml_table(&mut selected);
    result
}

/// Project the known retired settings and select a provisioned resolver table. Every other TOML
/// value is preserved exactly.
#[cfg(any(target_os = "linux", test))]
fn project(bytes: &[u8], ram_lfe: Option<&[u8]>) -> Result<(Zeroizing<Vec<u8>>, bool)> {
    ensure!(
        !bytes.is_empty() && bytes.len() as u64 <= LIMIT,
        "config retirement input bound differs"
    );
    let mut table: toml::Table = toml::from_str(
        std::str::from_utf8(bytes).map_err(|_| eyre!("config retirement input is not UTF-8"))?,
    )
    .map_err(|_| eyre!("config retirement input is not TOML"))?;
    let result = (|| {
        ensure!(
            !table.contains_key("extends") && !table.contains_key("profile"),
            "config retirement forbids inherited configuration"
        );
        let mut retired = match table.get_mut("zk") {
            Some(value) => {
                let zk = value
                    .as_table_mut()
                    .ok_or_else(|| eyre!("config retirement zk is not a table"))?;
                if let Some(value) = zk.get("halo2") {
                    ensure!(value.is_table(), "retired zk.halo2 is not a table");
                }
                zk.remove("halo2").is_some_and(|value| {
                    let mut retired = toml::Table::new();
                    retired.insert("retired".into(), value);
                    crate::soracloud::zeroize_taira_toml_table(&mut retired);
                    true
                })
            }
            None => false,
        };
        if let Some(runtime) = table.get_mut("soracloud_runtime") {
            let runtime = runtime
                .as_table_mut()
                .ok_or_else(|| eyre!("config retirement soracloud_runtime is not a table"))?;
            if let Some(egress) = runtime.get("egress") {
                // Only the unused, deny-by-default table shipped on Taira can be
                // retired automatically. Refuse operator policy or unknown fields.
                let shipped = toml::toml! {
                    default_allow = false
                    allowed_hosts = []
                    rate_per_minute = 600
                    max_bytes_per_minute = 104857600
                };
                ensure!(
                    egress.as_table() == Some(&shipped),
                    "retired soracloud_runtime.egress differs from the Taira defaults"
                );
                runtime.remove("egress");
                retired = true;
            }
        }
        retired |= expand_base_storage(&mut table)?;
        let selected = match ram_lfe {
            Some(input) => select_ram_lfe(&mut table, input)?,
            None => false,
        };
        let changed = retired || selected;
        let output = if changed {
            let rendered = Zeroizing::new(
                toml::to_string(&table).map_err(|_| eyre!("cannot encode retired config"))?,
            );
            Zeroizing::new(rendered.as_bytes().to_vec())
        } else {
            Zeroizing::new(bytes.to_vec())
        };
        ensure!(
            output.len() as u64 <= LIMIT,
            "config retirement output bound differs"
        );
        Ok((output, changed))
    })();
    crate::soracloud::zeroize_taira_toml_table(&mut table);
    result
}

#[cfg(any(target_os = "linux", test))]
fn validate_config(bytes: &[u8], path: &Path) -> Result<()> {
    use iroha_config::node_config::{NodeConfigOptions, NodeFile, open_node_config};
    let table: toml::Table = toml::from_str(std::str::from_utf8(bytes)?)
        .map_err(|_| eyre!("projected config is not TOML"))?;
    // The actual node schema validates the projection; unknown remaining keys stay errors.
    let reader = open_node_config(
        NodeFile::Verified {
            path: path.into(),
            table,
        },
        NodeConfigOptions { sora: true },
    )
    .map_err(|_| eyre!("projected validator config cannot load"))?;
    let selected = iroha_config::sora_profile::SoraProfileSelection::from_reader(reader.reader());
    let (user, _) = reader
        .read()
        .map_err(|_| eyre!("projected validator config does not match current schema"))?;
    let mut config = user
        .parse()
        .map_err(|_| eyre!("projected validator config fails runtime validation"))?;
    selected.apply(&mut config);
    config.apply_storage_budget();
    ensure!(
        iroha_config::sora_profile::retained_taira_storage_ready(&config)
            || iroha_config::sora_profile::canonical_taira_storage_ready(&config),
        "projected validator storage differs from the exact Taira targets"
    );
    Ok(())
}

#[cfg(target_os = "linux")]
fn config_paths(plan: &json::Value, role: &str) -> Result<(PathBuf, PathBuf, PathBuf)> {
    let (source, staged, original) =
        crate::taira_config_retirement_evidence::config_paths(plan, role)?;
    Ok((source.into(), staged.into(), original.into()))
}

#[cfg(target_os = "linux")]
fn stamp(path: &Path) -> Result<json::Value> {
    require_root_no_symlink_ancestors(path, "retirement config")?;
    let m = fs::symlink_metadata(path)?;
    ensure!(m.is_file(), "retirement config is not a regular file");
    let ns = |s: i64, n: i64| {
        u64::try_from(i128::from(s) * 1_000_000_000 + i128::from(n))
            .map_err(|_| eyre!("config retirement timestamp differs"))
    };
    let value = json::to_value(&vec![
        m.dev(),
        m.ino(),
        u64::from(m.mode()),
        u64::from(m.uid()),
        u64::from(m.gid()),
        m.nlink(),
        m.len(),
        ns(m.mtime(), m.mtime_nsec())?,
        ns(m.ctime(), m.ctime_nsec())?,
    ])?;
    stamp_value(&value)?;
    Ok(value)
}

#[cfg(target_os = "linux")]
fn private_bytes(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    require_root_no_symlink_ancestors(path, "retirement private config")?;
    let pinned = pin_owner_private_file(path, "retirement private config")?;
    let bytes = Zeroizing::new(read_pinned_bytes(
        path,
        "retirement private config",
        pinned.file,
        &pinned.snapshot,
        LIMIT,
    )?);
    stamp(path)?;
    Ok(bytes)
}

/// Read an optional root-private input. Only an absent file counts as not provisioned.
#[cfg(target_os = "linux")]
fn optional_private_bytes(path: &Path) -> Result<Option<Zeroizing<Vec<u8>>>> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
        Ok(_) => private_bytes(path).map(Some),
    }
}

/// Name this operation's retained resolver input beside its retained original config.
#[cfg(any(target_os = "linux", test))]
fn retained_ram_lfe(original: &Path) -> Result<PathBuf> {
    let name = original
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .and_then(|name| name.strip_suffix(".retirement-original"))
        .ok_or_else(|| eyre!("retirement original path differs"))?;
    Ok(original.with_file_name(format!("{name}.retirement-ram-lfe")))
}

#[cfg(target_os = "linux")]
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    require_root_no_symlink_ancestors(path, "retirement output")?;
    let parent = path
        .parent()
        .ok_or_else(|| eyre!("retirement output lacks parent"))?;
    require_root_directory(parent, false, "retirement output parent")?;
    let before = fs::symlink_metadata(parent)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary
        .as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    require_root_no_symlink_ancestors(path, "retirement output")?;
    let after = fs::symlink_metadata(parent)?;
    ensure!(
        (before.dev(), before.ino(), before.uid(), before.mode())
            == (after.dev(), after.ino(), after.uid(), after.mode()),
        "retirement output parent changed"
    );
    temporary
        .persist_noclobber(path)
        .map_err(|_| eyre!("cannot publish fresh config retirement output"))?;
    File::open(parent)?.sync_all()?;
    ensure!(
        private_bytes(path)?.as_slice() == bytes,
        "retirement output publication differs"
    );
    Ok(())
}

#[cfg(target_os = "linux")]
fn read_receipt(directory: &Path, name: &str) -> Result<json::Value> {
    json::from_slice(&maintenance::public_bytes(&directory.join(name), LIMIT)?)
        .map_err(|_| eyre!("config retirement receipt is invalid"))
}

#[cfg(target_os = "linux")]
fn vacant(
    plan: &json::Value,
    scope: &maintenance::MaintenanceScope,
    deadline: Instant,
) -> Result<()> {
    let units = field(plan, "units")?
        .as_array()
        .ok_or_else(|| eyre!("retirement units missing"))?;
    for (row, role) in units.iter().zip(super::super::VALIDATOR_SLUGS) {
        let unit = format!(
            "{}.service",
            role.replacen("taira-validator-", "taira-kusd-validator-", 1)
        );
        let fragment = Path::new("/etc/systemd/system").join(&unit);
        require_root_no_symlink_ancestors(&fragment, "retirement unit")?;
        let (file, snap) = open_pinned_regular(&fragment, "retirement unit")?;
        ensure!(
            snap.uid == 0 && snap.mode & 0o022 == 0,
            "retirement unit custody differs"
        );
        let bytes = read_pinned_bytes(&fragment, "retirement unit", file, &snap, LIMIT)?;
        ensure!(
            bytes == BASE64.decode(text(row, "before")?)?
                || bytes == BASE64.decode(text(row, "after")?)?,
            "retirement unit differs from plan"
        );
        let loaded = run_host_command(
            SYSTEMCTL,
            &[
                "show",
                "--all",
                "--property=FragmentPath",
                "--property=DropInPaths",
                "--property=NeedDaemonReload",
                &unit,
            ],
            deadline,
        )?;
        let text_loaded = std::str::from_utf8(&loaded)?;
        let props = text_loaded
            .lines()
            .map(|line| {
                line.split_once('=')
                    .ok_or_else(|| eyre!("retirement loaded-unit evidence differs"))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        ensure!(
            props.len() == 3
                && props.get("FragmentPath").copied() == fragment.to_str()
                && props.get("DropInPaths").copied() == Some("")
                && matches!(props.get("NeedDaemonReload").copied(), Some("yes" | "no")),
            "retirement loaded unit differs"
        );
        let evidence = run_host_command(
            SYSTEMCTL,
            &[
                "show",
                "--all",
                "--property=ActiveState",
                "--property=SubState",
                "--property=MainPID",
                "--property=ControlPID",
                "--property=ControlGroup",
                "--property=Job",
                &unit,
            ],
            deadline,
        )?;
        if let Some(group) = validate_vacant_unit_evidence(&evidence, true)? {
            require_root_directory(&group, false, "retirement cgroup")?;
            ensure!(
                rustix::fs::statfs(&group)?.f_type as u64 == 0x6367_7270
                    && fs::read_to_string(group.join("cgroup.events"))?
                        .lines()
                        .filter(|s| s.starts_with("populated "))
                        .collect::<Vec<_>>()
                        == ["populated 0"],
                "retirement cgroup is not empty"
            );
        }
    }
    require_no_live_path_references(&scope.vacant_paths(), deadline)
}

#[cfg(target_os = "linux")]
fn run(action: Action, request: &maintenance::MaintenanceRequest) -> Result<json::Value> {
    let directory = Path::new(&request.operation_directory);
    let deadline = Instant::now() + Duration::from_secs(120);
    let plan_bytes = maintenance::public_bytes(&directory.join("intent.json"), 8 * LIMIT)?;
    let plan: json::Value = json::from_slice(&plan_bytes)?;
    let scope = maintenance::maintenance_scope(request, &plan)?;
    ensure!(
        std::env::current_exe()? == scope.candidate_cli
            && crate::compiled_build_identity()?.release_source_commit()? == text(&plan, "commit")?,
        "retirement executable differs from planned candidate"
    );
    let previous_daemons = maintenance::PreviousDaemonsGuard::admit(&scope, deadline)?;
    let check = || -> Result<()> {
        maintenance::verify_owner(request, &scope, deadline, action == Action::Restore)?;
        ensure!(
            maintenance::public_bytes(&directory.join("intent.json"), 8 * LIMIT)? == plan_bytes,
            "retirement plan changed"
        );
        previous_daemons.revalidate(deadline)?;
        for role in super::super::VALIDATOR_SLUGS {
            let (source, _, _) = config_paths(&plan, role)?;
            let target = source
                .parent()
                .and_then(Path::parent)
                .ok_or_else(|| eyre!("retirement target lacks release"))?;
            let selector = PathBuf::from(format!("/data/taira-kusd/srv/taira/{role}/current"));
            require_root_no_symlink_ancestors(&selector, "retirement selector")?;
            ensure!(
                fs::symlink_metadata(&selector)?.uid() == 0 && fs::read_link(&selector)? == target,
                "retirement config selector changed"
            );
        }
        if action != Action::Prepare {
            vacant(&plan, &scope, deadline)?;
        }
        previous_daemons.revalidate(deadline)
    };
    check()?;
    if action == Action::Install {
        let checkpoints = read_receipt(directory, "checkpoint-stopped.json")?;
        let checkpoints = checkpoints
            .as_array()
            .ok_or_else(|| eyre!("retirement stopped checkpoints missing"))?;
        ensure!(
            checkpoints.len() == 4,
            "retirement requires all stopped checkpoints"
        );
        for (row, role) in checkpoints.iter().zip(super::super::VALIDATOR_SLUGS) {
            ensure!(
                text(row, "role")? == role
                    && field(row, "cohort_stopped")?.as_bool() == Some(true)
                    && field(row, "checkpoint_height")?
                        .as_u64()
                        .is_some_and(|height| height > 0),
                "retirement checkpoint ordering or stopped proof differs"
            );
        }
        let maintenance = read_receipt(directory, "stopped-owner-maintenance-result.json")?;
        ensure!(
            text(&maintenance, "schema")? == "taira.stopped-owner-maintenance.result.v1"
                && text(&maintenance, "operation")? == scope.operation
                && field(&maintenance, "all_four_stopped_owners_clean")?.as_bool() == Some(true),
            "retirement stopped-owner maintenance is incomplete"
        );
    }
    let name = match action {
        Action::Prepare => PREPARED,
        Action::Install => INSTALLED,
        Action::Restore => RESTORED,
    };
    // A receipt is immutable. An interrupted mutation can be continued only using the same
    // preparation and exact retained inode/content identities, never reconstructed authority.
    ensure!(
        !directory.join(RESTORED).try_exists()?,
        "retirement already restored; fresh update required"
    );
    if action != Action::Restore {
        ensure!(
            !directory.join(name).try_exists()?,
            "retirement action already completed"
        );
    }
    let mut result_rows = Vec::new();
    if action == Action::Prepare {
        // One read selects the same resolver table for the whole cohort.
        let ram_lfe = optional_private_bytes(Path::new(RAM_LFE_PROGRAMS))?;
        for role in super::super::VALIDATOR_SLUGS {
            check()?;
            let (path, staged, original) = config_paths(&plan, role)?;
            let before = stamp(&path)?;
            let input = private_bytes(&path)?;
            let (output, changed) =
                project(&input, ram_lfe.as_ref().map(|bytes| bytes.as_slice()))?;
            validate_config(&output, &path)?;
            ensure!(
                stamp(&path)? == before,
                "retirement source changed during preparation"
            );
            write_private(&original, &input)?;
            if let Some(bytes) = &ram_lfe {
                write_private(&retained_ram_lfe(&original)?, bytes)?;
            }
            write_private(&staged, &output)?;
            ensure!(
                stamp(&path)? == before,
                "retirement source changed during publication"
            );
            result_rows.push(norito::json!({"role":role, "source_path":(path.to_string_lossy().into_owned()), "staged_path":(staged.to_string_lossy().into_owned()), "original_path":(original.to_string_lossy().into_owned()), "changed":changed, "source_sha256":(sha256_hex(&input)), "output_sha256":(sha256_hex(&output)), "before_stamp":before, "staged_stamp":(stamp(&staged)?)}));
        }
    } else {
        let prepared = read_receipt(directory, PREPARED)?;
        validate_receipt(&prepared, &plan, "prepared")?;
        // Admit every slot before the first replacement. Each replacement rechecks custody.
        for row in rows(&prepared)? {
            let restored = if action == Action::Restore {
                restore_intent(directory, row, &scope.operation)?
            } else {
                None
            };
            validate_private_relation(row, false, restored.as_ref())?;
        }
        for row in rows(&prepared)? {
            check()?;
            let restored = if action == Action::Restore {
                restore_intent(directory, row, &scope.operation)?
            } else {
                None
            };
            validate_private_relation(row, false, restored.as_ref())?;
            let source = Path::new(text(row, "source_path")?);
            let staged = Path::new(text(row, "staged_path")?);
            let current = stamp(source)?;
            let old = current == *field(row, "before_stamp")?;
            let installed = same_renamed_file(&current, field(row, "staged_stamp")?)?;
            let already_restored = match restored.as_ref() {
                Some(stamp) => same_renamed_file(&current, stamp)?,
                None => false,
            };
            ensure!(
                old || installed || already_restored,
                "retirement target has unknown custody"
            );
            if action == Action::Install && field(row, "changed")?.as_bool() == Some(true) && old {
                ensure!(
                    stamp(staged)? == *field(row, "staged_stamp")?,
                    "retirement staged custody changed"
                );
                check()?;
                ensure!(
                    stamp(source)? == current && stamp(staged)? == *field(row, "staged_stamp")?,
                    "retirement custody changed before install"
                );
                fs::rename(staged, source)?;
                File::open(source.parent().unwrap())?.sync_all()?;
            } else if action == Action::Restore && installed {
                let original = private_bytes(Path::new(text(row, "original_path")?))?;
                let restore = source.with_file_name(format!(
                    ".{}.{}.retirement-restore",
                    source.file_name().unwrap().to_string_lossy(),
                    scope.operation
                ));
                if let Some(expected) = restored.as_ref() {
                    ensure!(
                        stamp(&restore)? == *expected
                            && private_bytes(&restore)?.as_slice() == original.as_slice(),
                        "retirement restore staging changed"
                    );
                } else {
                    write_private(&restore, &original)?;
                    let intent = norito::json!({"schema":(format!("{PREFIX}.restore-intent.v1")), "operation":(scope.operation.clone()), "role":(text(row,"role")?), "source_path":(text(row,"source_path")?), "source_sha256":(text(row,"source_sha256")?), "restore_path":(restore.to_string_lossy().into_owned()), "restore_stamp":(stamp(&restore)?)});
                    write_private(
                        &directory.join(format!(
                            "config-retirement-restore-{}.json",
                            text(row, "role")?
                        )),
                        &json::to_vec(&intent)?,
                    )?;
                }
                check()?;
                ensure!(
                    stamp(source)? == current,
                    "retirement target changed before restore"
                );
                fs::rename(&restore, source)?;
                File::open(source.parent().unwrap())?.sync_all()?;
            }
            check()?;
            let mut result = row.clone();
            result.as_object_mut().unwrap().insert(
                if action == Action::Install {
                    "installed_stamp"
                } else {
                    "restored_stamp"
                }
                .into(),
                stamp(source)?,
            );
            result_rows.push(result);
        }
    }
    check()?;
    let kind = match action {
        Action::Prepare => "prepared",
        Action::Install => "installed",
        Action::Restore => "restored",
    };
    let receipt = norito::json!({"schema":(format!("{PREFIX}.{kind}.v1")), "operation":(scope.operation.clone()), "source_commit":(text(&plan,"commit")?), "network_id":(text(&plan,"network_id")?), "rows":result_rows});
    validate_receipt(&receipt, &plan, kind)?;
    write_private(&directory.join(name), &json::to_vec(&receipt)?)?;
    Ok(receipt)
}

/// A durable per-slot restore intent binds the replacement inode before the rename.
#[cfg(target_os = "linux")]
fn restore_intent(
    directory: &Path,
    row: &json::Value,
    operation: &str,
) -> Result<Option<json::Value>> {
    let name = format!("config-retirement-restore-{}.json", text(row, "role")?);
    match fs::symlink_metadata(directory.join(&name)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(_) => {}
    }
    let intent = read_receipt(directory, &name)?;
    exact_fields(
        &intent,
        &[
            "schema",
            "operation",
            "role",
            "source_path",
            "source_sha256",
            "restore_path",
            "restore_stamp",
        ],
    )?;
    let source = Path::new(text(row, "source_path")?);
    let path = source.with_file_name(format!(
        ".{}.{}.retirement-restore",
        source.file_name().unwrap().to_string_lossy(),
        operation
    ));
    ensure!(
        text(&intent, "schema")? == format!("{PREFIX}.restore-intent.v1")
            && text(&intent, "operation")? == operation
            && text(&intent, "role")? == text(row, "role")?
            && text(&intent, "source_path")? == text(row, "source_path")?
            && text(&intent, "source_sha256")? == text(row, "source_sha256")?
            && text(&intent, "restore_path")? == path.to_string_lossy(),
        "retirement restore intent binding differs"
    );
    stamp_value(field(&intent, "restore_stamp")?)?;
    Ok(Some(field(&intent, "restore_stamp")?.clone()))
}

#[cfg(target_os = "linux")]
fn validate_private_relation(
    row: &json::Value,
    require_installed: bool,
    restored: Option<&json::Value>,
) -> Result<()> {
    let original_path = Path::new(text(row, "original_path")?);
    let original = private_bytes(original_path)?;
    let ram_lfe = optional_private_bytes(&retained_ram_lfe(original_path)?)?;
    ensure!(
        sha256_hex(&original) == text(row, "source_sha256")?,
        "retirement original digest differs"
    );
    let (projected, changed) = project(&original, ram_lfe.as_ref().map(|bytes| bytes.as_slice()))?;
    ensure!(
        Some(changed) == field(row, "changed")?.as_bool()
            && sha256_hex(&projected) == text(row, "output_sha256")?,
        "retirement semantic relation differs"
    );
    let source = Path::new(text(row, "source_path")?);
    let before = stamp(source)?;
    let current = private_bytes(source)?;
    let is_old =
        before == *field(row, "before_stamp")? && current.as_slice() == original.as_slice();
    let is_new = same_renamed_file(&before, field(row, "staged_stamp")?)?
        && current.as_slice() == projected.as_slice();
    if require_installed {
        ensure!(
            before == *field(row, "installed_stamp")? && (if changed { is_new } else { is_old }),
            "installed retirement config differs"
        );
    } else {
        let is_restored = match restored {
            Some(expected) => {
                same_renamed_file(&before, expected)? && current.as_slice() == original.as_slice()
            }
            None => false,
        };
        ensure!(
            is_old || is_new || is_restored,
            "retirement target is neither exact old nor projected config"
        );
        if is_old {
            let staged = Path::new(text(row, "staged_path")?);
            ensure!(
                stamp(staged)? == *field(row, "staged_stamp")?
                    && private_bytes(staged)?.as_slice() == projected.as_slice(),
                "retirement staged config differs"
            );
        }
    }
    ensure!(
        stamp(source)? == before,
        "retirement config changed during verification"
    );
    Ok(())
}

/// Independently consume retained private configs and verify the exact installed projection.
#[cfg(target_os = "linux")]
pub(crate) fn verify_installed_retirement(
    prepared: &json::Value,
    installed: &json::Value,
    plan: &json::Value,
) -> Result<()> {
    validate_retirement_records(prepared, installed, plan)?;
    for row in rows(installed)? {
        validate_private_relation(row, true, None)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "taira_validator_config_retirement_tests.rs"]
mod tests;
