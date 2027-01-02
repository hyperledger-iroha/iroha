//! Native projection of a freshly generated Taira validator into its public reset layout.
//!
//! Generate on the validator host and retain the owner-private localnet directory at its exact
//! absolute path. The projected config still reads `torii.account_onboarding.private_key_file`,
//! `torii.faucet.private_key_file`, the public `streaming.codec.rans_tables_path`, and
//! `nexus.registry.manifest_directory` there. Signed genesis binds the native semantic manifest
//! digest; retain the generated public manifest receipt for exact byte custody. This command does
//! not produce a standalone config bundle or relocate those required inputs. The generated HTTP
//! binding must match the generated ML-DSA identity in `runtime/operator-signer.key` before
//! the explicit Ed25519 deployment key replaces it. The ledger/faucet and onboarding
//! identities remain unchanged. The Torii listener uses the specified bind interface at the
//! generated port. P2P bindings stay unchanged.
//! The three optional `--staging-*` arguments instead bind every generated listener
//! and state destination to one separate owner-only private successor root. They
//! never project a staging validator into the serving state tree.

use super::*;
use iroha::data_model::NetworkId;
use zeroize::Zeroizing;

const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

/// Materialize one generated validator without exporting its private configuration.
#[derive(clap::Args, Debug)]
pub(super) struct MaterializeValidatorConfig {
    /// Optional independently approved private successor layout.
    #[command(flatten)]
    staging: runtime_clients::StagedRuntimeArgs,
    /// Inherited owner-private generated validator configuration descriptor.
    #[arg(long, value_name = "FD", value_parser = clap::value_parser!(u32).range(3..=65535))]
    config_fd: u32,
    /// Exact native generator output directory containing genesis identity and HTTP signer custody.
    #[arg(long, value_name = "PATH")]
    localnet_dir: PathBuf,
    /// Canonical target role; its ordinal must match the generated peer storage paths.
    #[arg(long, value_parser = VALIDATOR_SLUGS)]
    validator: String,
    /// Independently reviewed canonical checked identity of the generated signed genesis.
    #[arg(long, value_name = "NETWORK_ID", value_parser = checked_network_id)]
    network_id: NetworkId,
    /// Exact installed signed-genesis artifact path for this validator.
    #[arg(long, value_name = "PATH")]
    genesis_file: PathBuf,
    /// Dedicated canonical Ed25519 HTTP operator-authentication public key.
    #[arg(long, value_name = "PUBLIC_KEY", value_parser = checked_operator_key)]
    operator_public_key: PublicKey,
    /// Final Torii listener as canonical IP:PORT; its port must match the generated config.
    #[arg(long, value_name = "IP:PORT", value_parser = checked_torii_bind_address)]
    torii_bind_address: std::net::SocketAddr,
    /// Additional socket-observed proxy hop permitted to forward client addresses.
    /// Repeat for each approved host; loopback proxies are included automatically.
    #[arg(long, value_name = "IP", value_parser = checked_trusted_proxy_ip)]
    trusted_proxy_ip: Vec<std::net::IpAddr>,
    /// Fresh owner-private output; an existing file is never replaced.
    #[arg(long, value_name = "PATH")]
    output: PathBuf,
}

fn checked_network_id(value: &str) -> Result<NetworkId, String> {
    let network: NetworkId = value
        .parse()
        .map_err(|_| "network identity must be a canonical checked NetworkId".to_owned())?;
    if network.to_string() != value {
        return Err("network identity must be a canonical checked NetworkId".to_owned());
    }
    Ok(network)
}

fn checked_operator_key(value: &str) -> Result<PublicKey, String> {
    validator_operator_public_key(value)
        .map_err(|_| "operator public key must be canonical Ed25519".to_owned())
}

fn checked_torii_bind_address(value: &str) -> Result<std::net::SocketAddr, String> {
    let address = value.parse::<std::net::SocketAddr>().map_err(|_| {
        "Torii bind address must be a canonical IP:PORT with a nonzero port".to_owned()
    })?;
    if address.port() == 0
        || address.to_string() != value
        || matches!(address, std::net::SocketAddr::V6(address) if address.scope_id() != 0)
    {
        return Err(
            "Torii bind address must be a canonical unscoped IP:PORT with a nonzero port"
                .to_owned(),
        );
    }
    Ok(address)
}

fn checked_trusted_proxy_ip(value: &str) -> Result<std::net::IpAddr, String> {
    let address = value
        .parse::<std::net::IpAddr>()
        .map_err(|_| "trusted proxy must be one canonical unicast IP address".to_owned())?;
    if address.to_string() != value
        || address.is_unspecified()
        || address.is_multicast()
        || matches!(address, std::net::IpAddr::V4(address) if address.is_broadcast())
        || matches!(address, std::net::IpAddr::V6(address) if address.to_ipv4_mapped().is_some())
    {
        return Err("trusted proxy must be one canonical unicast IP address".to_owned());
    }
    Ok(address)
}
/// Consume private bytes only through native descriptor custody and create a new private file.
pub(super) fn materialize(args: &MaterializeValidatorConfig) -> Result<()> {
    let staging = args.staging.layout()?;
    let staging_root = staging
        .as_ref()
        .map(runtime_clients::StagedRuntimeLayout::hold_root)
        .transpose()?;
    if let Some(layout) = &staging {
        for (path, label) in [
            (&args.localnet_dir, "generated network directory"),
            (&args.genesis_file, "installed signed genesis"),
            (&args.output, "staging validator config output"),
        ] {
            layout.validate_path(path, label)?;
        }
        if args.output.starts_with(&args.localnet_dir) || args.output == args.genesis_file {
            return Err(eyre!(
                "staging validator output must be separate from generated inputs"
            ));
        }
    }
    validate_absolute_normal_path(&args.localnet_dir, "generated network directory")?;
    validate_owner_private_dir(&args.localnet_dir, "generated network directory")?;
    validate_absolute_normal_path(&args.genesis_file, "installed signed genesis")?;
    let identity_path = args.localnet_dir.join("genesis.expected_hash");
    let (identity_file, identity_snapshot) =
        open_pinned_regular(&identity_path, "generated public genesis identity")?;
    let identity = read_pinned_bytes(
        &identity_path,
        "generated public genesis identity",
        identity_file,
        &identity_snapshot,
        128,
    )?;
    validate_generated_identity(&identity, &args.network_id)?;
    let runtime = args.localnet_dir.join("runtime");
    validate_owner_private_dir(&runtime, "generated runtime directory")?;
    let source_operator =
        crate::operator_key::load_operator_key_pair(&runtime.join("operator-signer.key"))?;
    let source_operator_public_key = source_operator.public_key().clone();
    drop(source_operator);
    let source = crate::client_config::read_inherited_private_file(
        args.config_fd,
        MAX_CONFIG_BYTES,
        "generated validator config",
    )?;
    let output = project_config(
        &source,
        &args.localnet_dir,
        &args.validator,
        &args.network_id,
        &args.genesis_file,
        &source_operator_public_key,
        &args.operator_public_key,
        args.torii_bind_address,
        &args.trusted_proxy_ip,
        staging.as_ref(),
    )?;
    if let Some(root) = &staging_root {
        root.check()?;
    }
    inputs::write_new_private(&args.output, &output)?;
    if let Some(root) = &staging_root {
        root.check()?;
    }
    Ok(())
}

fn validate_generated_identity(bytes: &[u8], network: &NetworkId) -> Result<()> {
    if bytes != format!("{network}\n").as_bytes() {
        return Err(eyre!(
            "generated public genesis identity differs from the independently reviewed NetworkId"
        ));
    }
    Ok(())
}

fn field_mut<'a>(table: &'a mut toml::Table, path: &[&str]) -> Result<&'a mut toml::Value> {
    let (last, parents) = path
        .split_last()
        .ok_or_else(|| eyre!("empty native configuration field path"))?;
    let mut cursor = table;
    for part in parents {
        cursor = cursor
            .get_mut(*part)
            .and_then(toml::Value::as_table_mut)
            .ok_or_else(|| eyre!("generated config omits required table `{part}`"))?;
    }
    cursor
        .get_mut(*last)
        .ok_or_else(|| eyre!("generated config omits required field `{last}`"))
}

fn state_paths(peer: usize) -> Vec<(Vec<&'static str>, PathBuf, &'static str)> {
    let state = PathBuf::from(format!("state/peer{peer}"));
    vec![
        (
            vec!["sumeragi", "records_dir"],
            state.join("sumeragi-records"),
            "sumeragi-records",
        ),
        (
            vec!["sumeragi", "installation_log"],
            state.join("sumeragi-installation.log"),
            "sumeragi-installation.log",
        ),
        (
            vec!["kura", "store_dir"],
            PathBuf::from(format!("storage/peer{peer}")),
            "storage",
        ),
        (
            vec!["soracloud_runtime", "state_dir"],
            state.join("soracloud_runtime"),
            "inrou-data/runtime",
        ),
        (
            vec!["tiered_state", "cold_store_root"],
            state.join("tiered_state"),
            "storage/tiered_state",
        ),
        (
            vec!["tiered_state", "da_store_root"],
            state.join("da_wsv_snapshots"),
            "storage/da_wsv_snapshots",
        ),
        (
            vec!["streaming", "session_store_dir"],
            state.join("streaming"),
            "storage/streaming",
        ),
        (
            vec![
                "network",
                "soranet_handshake",
                "pow",
                "revocation_store_path",
            ],
            state.join("soranet/ticket_revocations.norito"),
            "privacy/soranet/ticket_revocations.norito",
        ),
        (vec!["torii", "data_dir"], state.join("torii"), "torii-data"),
        (
            vec!["torii", "zk_prover_keys_dir"],
            state.join("torii/zk_prover/keys"),
            "torii-data/zk_prover/keys",
        ),
        (
            vec!["torii", "da_ingest", "replay_cache_store_dir"],
            state.join("torii/da_replay"),
            "torii-data/da_replay",
        ),
        (
            vec!["torii", "da_ingest", "manifest_store_dir"],
            state.join("torii/da_manifests"),
            "torii-data/da_manifests",
        ),
        (
            vec!["sorafs", "storage", "data_dir"],
            state.join("sorafs"),
            "sorafs-data",
        ),
        (
            vec!["sorafs", "por", "state_dir"],
            state.join("sorafs/por"),
            "sorafs-data/por",
        ),
    ]
}

fn validate_staged_dependencies(table: &toml::Table, source_root: &Path) -> Result<()> {
    for (fields, relative) in [
        (
            &["torii", "faucet", "private_key_file"][..],
            "runtime/ledger-signer.key",
        ),
        (
            &["torii", "account_onboarding", "private_key_file"][..],
            "runtime/onboarding-signer.key",
        ),
        (
            &["streaming", "codec", "rans_tables_path"][..],
            "codec/rans/tables/rans_seed0.toml",
        ),
    ] {
        let (last, parents) = fields
            .split_last()
            .ok_or_else(|| eyre!("dependency path is empty"))?;
        let mut cursor = table;
        for field in parents {
            cursor = cursor
                .get(*field)
                .and_then(toml::Value::as_table)
                .ok_or_else(|| {
                    eyre!("generated staging config omits a required dependency table")
                })?;
        }
        if cursor.get(*last).and_then(toml::Value::as_str) != source_root.join(relative).to_str() {
            return Err(eyre!(
                "generated staging dependency differs from its exact selected source"
            ));
        }
    }
    Ok(())
}

/// Nonces of signed app requests that a public validator remembers. A full cache refuses every new
/// signed request until the oldest nonce expires after five minutes, and the general default of
/// 10,000 is reached by 34 requests a second. A full cache of this size takes about 60 MiB.
const PUBLIC_REPLAY_CACHE_CAPACITY: i64 = 262_144;

/// Replace localnet-only admission with the finite public Torii policy.
///
/// Public edges set the socket-observed client in `X-Forwarded-For`. Torii
/// trusts loopback and explicitly selected proxy hosts to give
/// public callers distinct rate-limit identities. Localnet bypasses are removed
/// entirely so malformed forwarded chains cannot inherit a loopback exemption.
fn project_public_torii_ingress(
    torii: &mut toml::Table,
    trusted_proxy_ips: &[std::net::IpAddr],
) -> Result<()> {
    use iroha_config::parameters::defaults::torii;

    for (field, configured) in [
        (
            "preauth_rate_per_ip_per_sec",
            torii::PREAUTH_RATE_PER_IP_PER_SEC,
        ),
        ("preauth_burst_per_ip", torii::PREAUTH_BURST_PER_IP),
        (
            "tx_rate_per_authority_per_sec",
            torii::TX_RATE_PER_AUTHORITY_PER_SEC,
        ),
        ("tx_burst_per_authority", torii::TX_BURST_PER_AUTHORITY),
        (
            "query_rate_per_authority_per_sec",
            torii::QUERY_RATE_PER_AUTHORITY_PER_SEC,
        ),
        (
            "query_burst_per_authority",
            torii::QUERY_BURST_PER_AUTHORITY,
        ),
        (
            "deploy_rate_per_origin_per_sec",
            torii::DEPLOY_RATE_PER_ORIGIN_PER_SEC,
        ),
        ("deploy_burst_per_origin", torii::DEPLOY_BURST_PER_ORIGIN),
    ] {
        let value = configured.ok_or_else(|| eyre!("public Torii `{field}` must be finite"))?;
        torii.insert(field.into(), toml::Value::Integer(i64::from(value)));
    }
    torii.insert(
        "app_auth_replay_cache_capacity".into(),
        toml::Value::Integer(PUBLIC_REPLAY_CACHE_CAPACITY),
    );

    torii.insert("preauth_allow_cidrs".into(), toml::Value::Array(Vec::new()));
    torii.insert(
        "api_rate_limit_bypass_cidrs".into(),
        toml::Value::Array(Vec::new()),
    );
    let transport = torii
        .entry("transport")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()))
        .as_table_mut()
        .ok_or_else(|| eyre!("generated Torii transport must be a table"))?;
    let mut proxies = vec!["127.0.0.1/32".to_owned(), "::1/128".to_owned()];
    for address in trusted_proxy_ips {
        checked_trusted_proxy_ip(&address.to_string()).map_err(|error| eyre!(error))?;
        let host = format!("{address}/{}", if address.is_ipv4() { 32 } else { 128 });
        if !proxies.contains(&host) {
            proxies.push(host);
        }
    }
    transport.insert(
        "trusted_proxy_cidrs".into(),
        toml::Value::Array(proxies.into_iter().map(toml::Value::String).collect()),
    );
    Ok(())
}
#[allow(clippy::too_many_arguments)]
fn project_config(
    bytes: &[u8],
    source_root: &Path,
    validator: &str,
    network: &NetworkId,
    genesis_file: &Path,
    source_operator_key: &PublicKey,
    operator_key: &PublicKey,
    torii_bind_address: std::net::SocketAddr,
    trusted_proxy_ips: &[std::net::IpAddr],
    staging: Option<&runtime_clients::StagedRuntimeLayout>,
) -> Result<Zeroizing<Vec<u8>>> {
    validate_absolute_normal_path(source_root, "generated network directory")?;
    validate_absolute_normal_path(genesis_file, "installed signed genesis")?;
    let peer = VALIDATOR_SLUGS
        .iter()
        .position(|role| *role == validator)
        .ok_or_else(|| eyre!("unknown canonical public validator role"))?;
    if let Some(layout) = staging {
        layout.validate_path(source_root, "generated network directory")?;
        layout.validate_path(genesis_file, "installed signed genesis")?;
        if torii_bind_address
            != std::net::SocketAddr::from(([127, 0, 0, 1], layout.api_port(peer)?))
        {
            return Err(eyre!(
                "staging Torii listener must retain the selected private loopback port"
            ));
        }
    }
    // Kagami generates the local HTTP identity with the account algorithm. The
    // signed deployment inventory independently pins its replacement to Ed25519.
    let generated_operator = source_operator_key.to_string();
    if source_operator_key.try_algorithm().ok() != Some(Algorithm::MlDsa)
        || generated_operator.parse::<PublicKey>().ok().as_ref() != Some(source_operator_key)
    {
        return Err(eyre!("generated HTTP operator must be canonical ML-DSA"));
    }
    validator_operator_public_key(&operator_key.to_string())?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(eyre!(
            "generated validator config is empty or exceeds its bound"
        ));
    }
    let text =
        std::str::from_utf8(bytes).map_err(|_| eyre!("generated validator config is not UTF-8"))?;
    let mut table: toml::Table =
        toml::from_str(text).map_err(|_| eyre!("generated validator config is not valid TOML"))?;
    let result = (|| {
        if table.contains_key("extends")
            || table.contains_key("snapshot")
            || table.get("chain").and_then(toml::Value::as_str) != Some(CHAIN_ID)
            || table
                .get("chain_discriminant")
                .and_then(toml::Value::as_integer)
                != Some(i64::from(CHAIN_DISCRIMINANT))
        {
            return Err(eyre!(
                "source is not the exact generated Taira configuration shape"
            ));
        }
        if let Some(layout) = staging {
            runtime_clients::validate_staged_config_ports(&table, peer, layout)?;
            validate_staged_dependencies(&table, source_root)?;
        }
        let registry = table
            .get("nexus")
            .and_then(toml::Value::as_table)
            .and_then(|nexus| nexus.get("registry"))
            .and_then(toml::Value::as_table)
            .ok_or_else(|| eyre!("generated Taira config omits its lane manifest registry"))?;
        if registry.contains_key("cache_directory")
            || registry
                .get("manifest_directory")
                .and_then(toml::Value::as_str)
                != source_root.join("lane-manifests").to_str()
        {
            return Err(eyre!(
                "generated Taira lane manifest registry has a foreign directory or cache overlay"
            ));
        }
        let genesis = table
            .get_mut("genesis")
            .and_then(toml::Value::as_table_mut)
            .ok_or_else(|| eyre!("generated validator config omits genesis"))?;
        if genesis.contains_key("expected_hash")
            || genesis.contains_key("manifest_json")
            || genesis
                .get("expected_hash_file")
                .and_then(toml::Value::as_str)
                != Some("genesis.expected_hash")
            || genesis.get("file").and_then(toml::Value::as_str)
                != source_root.join("genesis.signed.nrt").to_str()
        {
            return Err(eyre!(
                "generated validator genesis binding differs from its exact source"
            ));
        }
        genesis.remove("expected_hash_file");
        genesis.insert(
            "expected_hash".into(),
            toml::Value::String(network.to_string()),
        );
        genesis.insert(
            "file".into(),
            toml::Value::String(
                genesis_file
                    .to_str()
                    .ok_or_else(|| eyre!("installed genesis path must be UTF-8"))?
                    .to_owned(),
            ),
        );
        let state_root = if let Some(layout) = staging {
            layout.validator_state_root(validator)?
        } else {
            Path::new("/data/taira-kusd/var/lib/taira").join(validator)
        };
        for (field, relative, destination) in state_paths(peer) {
            let value = field_mut(&mut table, &field)?;
            if value.as_str() != source_root.join(relative).to_str() {
                return Err(eyre!(
                    "generated validator state path differs at `{}`",
                    field.join(".")
                ));
            }
            *value = toml::Value::String(
                state_root
                    .join(destination)
                    .to_str()
                    .ok_or_else(|| eyre!("canonical state path must be UTF-8"))?
                    .to_owned(),
            );
        }
        let mut snapshot = toml::Table::new();
        snapshot.insert("mode".into(), toml::Value::String("read_write".into()));
        snapshot.insert(
            "store_dir".into(),
            toml::Value::String(
                state_root
                    .join("snapshots")
                    .to_str()
                    .expect("fixed UTF-8 state path")
                    .to_owned(),
            ),
        );
        table.insert("snapshot".into(), toml::Value::Table(snapshot));
        let torii = table
            .get_mut("torii")
            .and_then(toml::Value::as_table_mut)
            .ok_or_else(|| eyre!("generated validator config omits Torii"))?;
        let generated_address = torii
            .get("address")
            .and_then(toml::Value::as_str)
            .ok_or_else(|| eyre!("generated validator config omits its Torii listener"))?;
        let generated_address: iroha_primitives::addr::SocketAddr =
            json::from_value(Value::String(generated_address.to_owned()))
                .map_err(|_| eyre!("generated Torii listener is not a canonical address"))?;
        if torii_bind_address.port() == 0
            || torii_bind_address.port() != generated_address.port()
            || matches!(torii_bind_address, std::net::SocketAddr::V6(address) if address.scope_id() != 0)
        {
            return Err(eyre!(
                "final Torii listener must be unscoped and retain the exact nonzero generated port"
            ));
        }
        torii.insert(
            "address".into(),
            toml::Value::String(
                iroha_primitives::addr::SocketAddr::from(torii_bind_address).to_literal(),
            ),
        );
        project_public_torii_ingress(torii, trusted_proxy_ips)?;
        let generated_signatures = torii
            .get("operator_signatures")
            .and_then(toml::Value::as_table)
            .ok_or_else(|| eyre!("generated validator omits its HTTP operator binding"))?;
        let expected_source_keys = [toml::Value::String(generated_operator)];
        if generated_signatures.len() != 2
            || generated_signatures
                .get("enabled")
                .and_then(toml::Value::as_bool)
                != Some(true)
            || generated_signatures
                .get("allowed_public_keys")
                .and_then(toml::Value::as_array)
                .map(Vec::as_slice)
                != Some(expected_source_keys.as_slice())
        {
            return Err(eyre!(
                "generated validator HTTP operator binding differs from its native signer custody"
            ));
        }
        // The explicit deployment key replaces only the admitted generated HTTP binding.
        // Faucet and onboarding custody continue to reference their generated signers.
        let mut signatures = toml::Table::new();
        signatures.insert("enabled".into(), toml::Value::Boolean(true));
        signatures.insert(
            "allowed_public_keys".into(),
            toml::Value::Array(vec![toml::Value::String(operator_key.to_string())]),
        );
        torii.insert("operator_signatures".into(), toml::Value::Table(signatures));
        let rendered = Zeroizing::new(
            toml::to_string_pretty(&table)
                .map_err(|_| eyre!("cannot materialize native public validator config"))?,
        );
        if rendered.len() as u64 > MAX_CONFIG_BYTES {
            return Err(eyre!("materialized validator config exceeds its bound"));
        }
        validate_validator_genesis_config(
            rendered.as_bytes(),
            genesis_file,
            &hex::encode(network.as_bytes()),
        )?;
        validate_validator_operator_config(rendered.as_bytes(), &operator_key.to_string())?;
        Ok(Zeroizing::new(rendered.as_bytes().to_vec()))
    })();
    crate::soracloud::zeroize_taira_toml_table(&mut table);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity() -> NetworkId {
        checked_network_id(
            "hash:97507E381726890C14F116C07577A26146286D6B2C2747F902FC08D8FBE4731D#DF02",
        )
        .expect("canonical public test identity")
    }

    fn operator() -> PublicKey {
        iroha_test_samples::ALICE_KEYPAIR.public_key().clone()
    }

    fn source_operator() -> PublicKey {
        // Mirror iroha_deploy::sora_network::generate_account_key_pair so a
        // generator default change is visible at this boundary.
        static GENERATED: std::sync::LazyLock<PublicKey> = std::sync::LazyLock::new(|| {
            iroha_crypto::KeyPair::from_seed(
                b"generated HTTP fixture".to_vec(),
                Algorithm::default(),
            )
            .public_key()
            .clone()
        });
        GENERATED.clone()
    }

    fn insert(table: &mut toml::Table, fields: &[&str], value: toml::Value) {
        let (last, parents) = fields.split_last().expect("test field path");
        let mut cursor = table;
        for parent in parents {
            cursor = cursor
                .entry((*parent).to_owned())
                .or_insert_with(|| toml::Value::Table(toml::Table::new()))
                .as_table_mut()
                .expect("test table");
        }
        cursor.insert((*last).to_owned(), value);
    }

    fn source(peer: usize) -> toml::Table {
        let mut table = toml::Table::new();
        insert(&mut table, &["chain"], CHAIN_ID.into());
        insert(
            &mut table,
            &["chain_discriminant"],
            i64::from(CHAIN_DISCRIMINANT).into(),
        );
        insert(
            &mut table,
            &["private_key"],
            "opaque-test-value-preserved".into(),
        );
        insert(
            &mut table,
            &["genesis", "file"],
            "/generated/genesis.signed.nrt".into(),
        );
        insert(
            &mut table,
            &["genesis", "expected_hash_file"],
            "genesis.expected_hash".into(),
        );
        insert(
            &mut table,
            &["nexus", "registry", "manifest_directory"],
            "/generated/lane-manifests".into(),
        );
        for field in ["address", "public_address"] {
            insert(
                &mut table,
                &["network", field],
                iroha_primitives::addr::SocketAddr::from((
                    [127, 0, 0, 1],
                    1337 + u16::try_from(peer).expect("four validator fixture ordinals fit u16"),
                ))
                .to_literal()
                .into(),
            );
        }
        insert(
            &mut table,
            &["torii", "address"],
            iroha_primitives::addr::SocketAddr::from((
                [127, 0, 0, 1],
                8080 + u16::try_from(peer).expect("four validator fixture ordinals fit u16"),
            ))
            .to_literal()
            .into(),
        );
        insert(
            &mut table,
            &["torii", "operator_signatures", "enabled"],
            true.into(),
        );
        insert(
            &mut table,
            &["torii", "operator_signatures", "allowed_public_keys"],
            toml::Value::Array(vec![source_operator().to_string().into()]),
        );
        insert(
            &mut table,
            &["torii", "faucet", "private_key_file"],
            "/generated/runtime/ledger-signer.key".into(),
        );
        insert(
            &mut table,
            &["torii", "account_onboarding", "private_key_file"],
            "/generated/runtime/onboarding-signer.key".into(),
        );
        for (fields, relative, _) in state_paths(peer) {
            insert(
                &mut table,
                &fields,
                Path::new("/generated")
                    .join(relative)
                    .to_str()
                    .expect("test path")
                    .into(),
            );
        }
        table
    }

    fn project(table: &toml::Table, role: &str) -> Result<toml::Table> {
        let peer = VALIDATOR_SLUGS
            .iter()
            .position(|candidate| *candidate == role)
            .unwrap_or(0);
        project_with_torii_bind(
            table,
            role,
            (
                [0, 0, 0, 0],
                8080 + u16::try_from(peer).expect("four validator fixture ordinals fit u16"),
            )
                .into(),
        )
    }

    fn project_with_torii_bind(
        table: &toml::Table,
        role: &str,
        torii_bind_address: std::net::SocketAddr,
    ) -> Result<toml::Table> {
        let output = project_config(
            toml::to_string(table)?.as_bytes(),
            Path::new("/generated"),
            role,
            &identity(),
            Path::new("/installed/genesis.json"),
            &source_operator(),
            &operator(),
            torii_bind_address,
            &[],
            None,
        )?;
        Ok(toml::from_str(std::str::from_utf8(&output)?)?)
    }

    #[test]
    fn materialization_checks_generated_and_deployed_operator_algorithms_separately() {
        let project_pair = |generated: &PublicKey, installed: &PublicKey| {
            let mut table = source(0);
            insert(
                &mut table,
                &["torii", "operator_signatures", "allowed_public_keys"],
                toml::Value::Array(vec![generated.to_string().into()]),
            );
            project_config(
                toml::to_string(&table).unwrap().as_bytes(),
                Path::new("/generated"),
                VALIDATOR_SLUGS[0],
                &identity(),
                Path::new("/installed/genesis.json"),
                generated,
                installed,
                ([0, 0, 0, 0], 8080).into(),
                &[],
                None,
            )
        };
        let generated = source_operator();
        let deployed = operator();
        assert_eq!(generated.algorithm(), Algorithm::MlDsa);
        assert_eq!(deployed.algorithm(), Algorithm::Ed25519);
        project_pair(&generated, &deployed).expect("Kagami identity and explicit deployment key");
        // An internally consistent source binding is insufficient if its role is wrong.
        let other = iroha_test_samples::BOB_KEYPAIR.public_key();
        assert!(project_pair(other, &deployed).is_err());
        assert!(project_pair(&generated, &generated).is_err());
    }

    #[test]
    fn materialization_binds_every_validator_state_path_and_preserves_other_fields() {
        for (peer, role) in VALIDATOR_SLUGS.iter().enumerate() {
            let original = source(peer);
            let mut actual = project(&original, role).expect("exact generated input");
            for (fields, _, destination) in state_paths(peer) {
                assert_eq!(
                    field_mut(&mut actual, &fields).unwrap().as_str(),
                    Path::new("/data/taira-kusd/var/lib/taira")
                        .join(role)
                        .join(destination)
                        .to_str()
                );
            }
            assert_ne!(source_operator(), operator());
            assert_eq!(
                actual["torii"]["zk_prover_keys_dir"].as_str(),
                Path::new("/data/taira-kusd/var/lib/taira")
                    .join(role)
                    .join("torii-data/zk_prover/keys")
                    .to_str()
            );
            assert_eq!(
                actual["torii"]["operator_signatures"]["allowed_public_keys"],
                toml::Value::Array(vec![operator().to_string().into()])
            );
            assert_eq!(actual["torii"]["faucet"], original["torii"]["faucet"]);
            assert_eq!(
                actual["torii"]["account_onboarding"],
                original["torii"]["account_onboarding"]
            );
            assert_eq!(actual["private_key"], original["private_key"]);
            assert_eq!(actual["chain"], original["chain"]);
            assert_eq!(
                actual["genesis"]["expected_hash"].as_str(),
                Some(identity().to_string().as_str())
            );
            assert!(actual["genesis"].get("expected_hash_file").is_none());
            assert_eq!(actual["snapshot"]["mode"].as_str(), Some("read_write"));
            assert_eq!(
                actual["snapshot"]["store_dir"].as_str(),
                Path::new("/data/taira-kusd/var/lib/taira")
                    .join(role)
                    .join("snapshots")
                    .to_str()
            );
        }
    }

    fn staged_layout() -> runtime_clients::StagedRuntimeLayout {
        #[derive(clap::Parser)]
        struct Command {
            #[command(flatten)]
            staging: runtime_clients::StagedRuntimeArgs,
        }
        <Command as clap::Parser>::try_parse_from([
            "materialize-validator-config",
            "--staging-root",
            "/data/taira-kusd/private/runtime/taira-public-reset/private-candidate",
            "--staging-api-base-port",
            "28080",
            "--staging-p2p-base-port",
            "21337",
        ])
        .unwrap()
        .staging
        .layout()
        .unwrap()
        .unwrap()
    }

    fn staged_source(peer: usize, layout: &runtime_clients::StagedRuntimeLayout) -> toml::Table {
        let root = layout.root().join("network");
        let mut generated = source(peer);
        for (fields, relative, _) in state_paths(peer) {
            *field_mut(&mut generated, &fields).unwrap() =
                root.join(relative).to_str().unwrap().into();
        }
        for (fields, relative) in [
            (&["genesis", "file"][..], "genesis.signed.nrt"),
            (
                &["nexus", "registry", "manifest_directory"][..],
                "lane-manifests",
            ),
            (
                &["torii", "faucet", "private_key_file"][..],
                "runtime/ledger-signer.key",
            ),
            (
                &["torii", "account_onboarding", "private_key_file"][..],
                "runtime/onboarding-signer.key",
            ),
        ] {
            *field_mut(&mut generated, fields).unwrap() =
                root.join(relative).to_str().unwrap().into();
        }
        insert(
            &mut generated,
            &["streaming", "codec", "rans_tables_path"],
            root.join("codec/rans/tables/rans_seed0.toml")
                .to_str()
                .unwrap()
                .into(),
        );
        *field_mut(&mut generated, &["torii", "address"]).unwrap() =
            iroha_primitives::addr::SocketAddr::from((
                [127, 0, 0, 1],
                layout.api_port(peer).unwrap(),
            ))
            .to_literal()
            .into();
        for field in ["address", "public_address"] {
            *field_mut(&mut generated, &["network", field]).unwrap() =
                iroha_primitives::addr::SocketAddr::from((
                    [127, 0, 0, 1],
                    layout.p2p_port(peer).unwrap(),
                ))
                .to_literal()
                .into();
        }
        generated
    }

    fn project_staged(
        generated: &toml::Table,
        role: &str,
        layout: &runtime_clients::StagedRuntimeLayout,
    ) -> Result<toml::Table> {
        let peer = VALIDATOR_SLUGS
            .iter()
            .position(|candidate| *candidate == role)
            .unwrap();
        let bytes = project_config(
            toml::to_string(generated)?.as_bytes(),
            &layout.root().join("network"),
            role,
            &identity(),
            &layout.root().join("installed/genesis.signed.nrt"),
            &source_operator(),
            &operator(),
            ([127, 0, 0, 1], layout.api_port(peer)?).into(),
            &[],
            Some(layout),
        )?;
        Ok(toml::from_str(std::str::from_utf8(&bytes)?)?)
    }

    #[test]
    fn private_staging_projects_four_distinct_state_roots_without_serving_paths_or_signer_changes()
    {
        let layout = staged_layout();
        let mut roots = BTreeSet::new();
        for (peer, role) in VALIDATOR_SLUGS.iter().enumerate() {
            let generated = staged_source(peer, &layout);
            let original = toml::to_string(&generated).unwrap();
            let mut staged = project_staged(&generated, role, &layout).unwrap();
            let expected_root = layout.root().join("validators").join(role);
            assert!(roots.insert(expected_root.clone()));
            for (fields, _, destination) in state_paths(peer) {
                assert_eq!(
                    field_mut(&mut staged, &fields).unwrap().as_str(),
                    expected_root.join(destination).to_str()
                );
            }
            assert_eq!(
                staged["snapshot"]["store_dir"].as_str(),
                expected_root.join("snapshots").to_str()
            );
            assert_eq!(
                staged["network"]["address"],
                generated["network"]["address"]
            );
            assert_eq!(
                staged["network"]["public_address"],
                generated["network"]["public_address"]
            );
            assert_eq!(staged["torii"]["address"], generated["torii"]["address"]);
            assert_eq!(staged["torii"]["faucet"], generated["torii"]["faucet"]);
            assert_eq!(
                staged["torii"]["account_onboarding"],
                generated["torii"]["account_onboarding"]
            );
            assert_eq!(staged["private_key"], generated["private_key"]);
            assert!(
                !toml::to_string(&staged)
                    .unwrap()
                    .contains("/data/taira-kusd/var/lib/taira")
            );
            assert_eq!(toml::to_string(&generated).unwrap(), original);
        }
        assert_eq!(roots.len(), 4);
    }

    #[test]
    fn private_staging_rejects_serving_ports_cross_slot_listeners_and_foreign_source_roots() {
        let layout = staged_layout();
        let generated = staged_source(0, &layout);
        for (fields, port) in [
            (&["torii", "address"][..], 8080),
            (&["torii", "address"][..], 28081),
            (&["network", "address"][..], 1337),
            (&["network", "public_address"][..], 21338),
        ] {
            let mut changed = generated.clone();
            *field_mut(&mut changed, fields).unwrap() =
                iroha_primitives::addr::SocketAddr::from(([127, 0, 0, 1], port))
                    .to_literal()
                    .into();
            assert!(project_staged(&changed, VALIDATOR_SLUGS[0], &layout).is_err());
        }
        for fields in [
            &["torii", "faucet", "private_key_file"][..],
            &["torii", "account_onboarding", "private_key_file"][..],
            &["streaming", "codec", "rans_tables_path"][..],
        ] {
            let mut changed = generated.clone();
            *field_mut(&mut changed, fields).unwrap() =
                "/data/taira-kusd/private/runtime/taira-public-reset/serving-network/foreign.key"
                    .into();
            assert!(project_staged(&changed, VALIDATOR_SLUGS[0], &layout).is_err());
        }
        for (source_root, genesis, bind) in [
            (
                layout.root().join("network"),
                layout.root().join("installed/genesis.signed.nrt"),
                ([0, 0, 0, 0], 28080).into(),
            ),
            (
                PathBuf::from(
                    "/data/taira-kusd/private/runtime/taira-public-reset/other-candidate/network",
                ),
                layout.root().join("installed/genesis.signed.nrt"),
                ([127, 0, 0, 1], 28080).into(),
            ),
            (
                layout.root().join("network"),
                PathBuf::from(
                    "/data/taira-kusd/var/lib/taira/taira-validator-1/genesis.signed.nrt",
                ),
                ([127, 0, 0, 1], 28080).into(),
            ),
        ] {
            assert!(
                project_config(
                    toml::to_string(&generated).unwrap().as_bytes(),
                    &source_root,
                    VALIDATOR_SLUGS[0],
                    &identity(),
                    &genesis,
                    &source_operator(),
                    &operator(),
                    bind,
                    &[],
                    Some(&layout),
                )
                .is_err()
            );
        }
    }

    #[test]
    fn materialization_replaces_localnet_admission_with_distinct_public_clients() {
        use iroha_config::parameters::defaults::torii;

        let mut generated = source(0);
        for (field, value) in [
            ("preauth_rate_per_ip_per_sec", 1_000_000),
            ("preauth_burst_per_ip", 2_000_000),
            ("tx_rate_per_authority_per_sec", 1_000_000),
            ("tx_burst_per_authority", 2_000_000),
        ] {
            insert(&mut generated, &["torii", field], value.into());
        }
        for field in ["preauth_allow_cidrs", "api_rate_limit_bypass_cidrs"] {
            insert(
                &mut generated,
                &["torii", field],
                toml::Value::Array(vec!["127.0.0.0/8".into(), "::1/128".into()]),
            );
        }
        insert(
            &mut generated,
            &["torii", "transport", "trusted_proxy_cidrs"],
            toml::Value::Array(vec!["0.0.0.0/0".into()]),
        );

        let projected = project(&generated, VALIDATOR_SLUGS[0]).expect("public projection");
        let public = projected["torii"].as_table().expect("Torii table");
        for (field, expected) in [
            (
                "preauth_rate_per_ip_per_sec",
                torii::PREAUTH_RATE_PER_IP_PER_SEC,
            ),
            ("preauth_burst_per_ip", torii::PREAUTH_BURST_PER_IP),
            (
                "tx_rate_per_authority_per_sec",
                torii::TX_RATE_PER_AUTHORITY_PER_SEC,
            ),
            ("tx_burst_per_authority", torii::TX_BURST_PER_AUTHORITY),
            (
                "query_rate_per_authority_per_sec",
                torii::QUERY_RATE_PER_AUTHORITY_PER_SEC,
            ),
            (
                "query_burst_per_authority",
                torii::QUERY_BURST_PER_AUTHORITY,
            ),
            (
                "deploy_rate_per_origin_per_sec",
                torii::DEPLOY_RATE_PER_ORIGIN_PER_SEC,
            ),
            ("deploy_burst_per_origin", torii::DEPLOY_BURST_PER_ORIGIN),
        ] {
            assert_eq!(
                public[field].as_integer(),
                expected.map(i64::from),
                "{field}"
            );
        }
        assert_eq!(
            public["app_auth_replay_cache_capacity"].as_integer(),
            Some(262_144)
        );
        let no_bypass = toml::Value::Array(Vec::new());
        assert_eq!(public["preauth_allow_cidrs"], no_bypass);
        assert_eq!(public["api_rate_limit_bypass_cidrs"], no_bypass);
        assert_eq!(
            public["transport"]["trusted_proxy_cidrs"],
            toml::Value::Array(vec!["127.0.0.1/32".into(), "::1/128".into()])
        );
    }

    #[test]
    fn materialization_trusts_only_explicit_proxy_hosts_without_rate_bypass() {
        let mut torii = toml::Table::new();
        let ips = ["192.168.64.1", "2001:db8::1", "192.168.64.1", "127.0.0.1"]
            .map(|ip| checked_trusted_proxy_ip(ip).unwrap());
        project_public_torii_ingress(&mut torii, &ips).unwrap();
        assert_eq!(
            torii["transport"]["trusted_proxy_cidrs"],
            toml::Value::Array(vec![
                "127.0.0.1/32".into(),
                "::1/128".into(),
                "192.168.64.1/32".into(),
                "2001:db8::1/128".into(),
            ])
        );
        assert_eq!(torii["preauth_allow_cidrs"], toml::Value::Array(Vec::new()));
        assert_eq!(
            torii["api_rate_limit_bypass_cidrs"],
            toml::Value::Array(Vec::new())
        );
        for invalid in [
            "0.0.0.0",
            "::",
            "224.0.0.1",
            "ff02::1",
            "255.255.255.255",
            "192.168.64.0/24",
            "192.168.64.1:8080",
            "localhost",
            "::ffff:192.168.64.1",
        ] {
            assert!(checked_trusted_proxy_ip(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn materialization_projects_split_torii_bind_without_changing_p2p_or_signer_custody() {
        for (peer, role) in VALIDATOR_SLUGS.iter().enumerate() {
            let original = source(peer);
            let projected = project(&original, role).expect("explicit public Torii binding");
            let expected = iroha_primitives::addr::SocketAddr::from((
                [0, 0, 0, 0],
                8080 + u16::try_from(peer).unwrap(),
            ))
            .to_literal();
            assert_eq!(
                projected["torii"]["address"].as_str(),
                Some(expected.as_str())
            );
            // SoraNet state moves with validator storage while P2P bindings stay unchanged.
            let mut expected_network = original["network"].clone();
            expected_network["soranet_handshake"]["pow"]["revocation_store_path"] = format!(
                "/data/taira-kusd/var/lib/taira/{role}/privacy/soranet/ticket_revocations.norito"
            )
            .into();
            assert_eq!(projected["network"], expected_network);
            assert_eq!(projected["private_key"], original["private_key"]);
            assert_eq!(projected["torii"]["faucet"], original["torii"]["faucet"]);
            assert_eq!(
                projected["torii"]["account_onboarding"],
                original["torii"]["account_onboarding"]
            );
        }
    }

    #[test]
    fn materialization_rejects_invalid_torii_listener_and_port_drift() {
        for port in [0, 8081] {
            let error = project_with_torii_bind(
                &source(0),
                VALIDATOR_SLUGS[0],
                ([0, 0, 0, 0], port).into(),
            )
            .unwrap_err();
            assert!(error.to_string().contains("exact nonzero generated port"));
        }
        for value in [
            toml::Value::String("127.0.0.1:8080".into()),
            toml::Value::String("addr:127.0.0.1:8080#0000".into()),
            toml::Value::String(
                iroha_primitives::addr::SocketAddr::from(([127, 0, 0, 1], 0)).to_literal(),
            ),
            toml::Value::Integer(8080),
        ] {
            let mut changed = source(0);
            insert(&mut changed, &["torii", "address"], value);
            assert!(project(&changed, VALIDATOR_SLUGS[0]).is_err());
        }
        let mut missing = source(0);
        missing["torii"].as_table_mut().unwrap().remove("address");
        assert!(project(&missing, VALIDATOR_SLUGS[0]).is_err());
    }

    #[test]
    fn materialization_torii_bind_argument_requires_canonical_ip_and_nonzero_port() {
        for good in ["0.0.0.0:8080", "127.0.0.1:8083", "[::]:8080"] {
            assert_eq!(checked_torii_bind_address(good).unwrap().to_string(), good);
        }
        for bad in [
            "",
            "0.0.0.0",
            "0.0.0.0:0",
            "0.0.0.0:65536",
            "0.0.0.0:08080",
            "localhost:8080",
            "http://0.0.0.0:8080/",
            " 0.0.0.0:8080",
            "0.0.0.0:8080 ",
            "[0:0:0:0:0:0:0:0]:8080",
            "[fe80::1%2]:8080",
        ] {
            assert!(checked_torii_bind_address(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn materialization_rejects_changed_missing_and_wrong_peer_state_paths() {
        for (fields, _, _) in state_paths(0) {
            let mut changed = source(0);
            *field_mut(&mut changed, &fields).unwrap() = "/other/private-state".into();
            assert!(
                project(&changed, VALIDATOR_SLUGS[0]).is_err(),
                "{}",
                fields.join(".")
            );
            *field_mut(&mut changed, &fields).unwrap() = toml::Value::Integer(1);
            assert!(project(&changed, VALIDATOR_SLUGS[0]).is_err());
            let (last, parents) = fields.split_last().unwrap();
            let mut cursor = &mut changed;
            for parent in parents {
                cursor = cursor.get_mut(*parent).unwrap().as_table_mut().unwrap();
            }
            cursor.remove(*last);
            assert!(project(&changed, VALIDATOR_SLUGS[0]).is_err());
        }
        assert!(project(&source(1), VALIDATOR_SLUGS[0]).is_err());
        assert!(project(&source(0), "taira-validator-5").is_err());
    }

    #[test]
    fn materialization_rejects_inheritance_identity_drift_and_source_bindings() {
        for (path, value) in [
            (
                vec!["extends"],
                toml::Value::String("elsewhere.toml".into()),
            ),
            (vec!["chain"], toml::Value::String("other-chain".into())),
            (vec!["chain_discriminant"], toml::Value::Integer(1)),
            (
                vec!["genesis", "file"],
                toml::Value::String("/other/genesis.signed.nrt".into()),
            ),
            (
                vec!["genesis", "expected_hash_file"],
                toml::Value::String("other.hash".into()),
            ),
            (
                vec!["genesis", "expected_hash"],
                toml::Value::String(identity().to_string()),
            ),
            (
                vec!["genesis", "manifest_json"],
                toml::Value::String("unbound.json".into()),
            ),
            (
                vec!["nexus", "registry"],
                toml::Value::Table(toml::Table::new()),
            ),
            (
                vec!["nexus", "registry", "manifest_directory"],
                toml::Value::String("/other/lane-manifests".into()),
            ),
            (
                vec!["nexus", "registry", "cache_directory"],
                toml::Value::String("/generated/cache".into()),
            ),
            (vec!["snapshot"], toml::Value::Table(toml::Table::new())),
            (
                vec!["torii", "operator_signatures"],
                toml::Value::Table(toml::Table::new()),
            ),
        ] {
            let mut changed = source(0);
            insert(&mut changed, &path, value);
            assert!(
                project(&changed, VALIDATOR_SLUGS[0]).is_err(),
                "{}",
                path.join(".")
            );
        }
        let signatures_path = ["torii", "operator_signatures"];
        for (field, value) in [
            ("enabled", toml::Value::Boolean(false)),
            ("enabled", toml::Value::String("private-test-marker".into())),
            ("allowed_public_keys", toml::Value::Array(vec![])),
            (
                "allowed_public_keys",
                toml::Value::String(source_operator().to_string()),
            ),
            (
                "allowed_public_keys",
                toml::Value::Array(vec![operator().to_string().into()]),
            ),
            (
                "allowed_public_keys",
                toml::Value::Array(vec!["invalid-key".into()]),
            ),
            (
                "allowed_public_keys",
                toml::Value::Array(vec![
                    source_operator().to_string().into(),
                    source_operator().to_string().into(),
                ]),
            ),
            ("allow_node_key", toml::Value::Boolean(false)),
            ("extra", toml::Value::Boolean(true)),
        ] {
            let mut changed = source(0);
            insert(
                &mut changed,
                &["torii", "operator_signatures", field],
                value,
            );
            let error = project(&changed, VALIDATOR_SLUGS[0]).unwrap_err();
            assert!(
                error.to_string().contains("native signer custody"),
                "{field}"
            );
            assert!(!error.to_string().contains("private-test-marker"));
        }
        for field in ["enabled", "allowed_public_keys"] {
            let mut changed = source(0);
            field_mut(&mut changed, &signatures_path)
                .unwrap()
                .as_table_mut()
                .unwrap()
                .remove(field);
            assert!(project(&changed, VALIDATOR_SLUGS[0]).is_err(), "{field}");
        }
        let mut missing = source(0);
        missing["torii"]
            .as_table_mut()
            .unwrap()
            .remove("operator_signatures");
        assert!(project(&missing, VALIDATOR_SLUGS[0]).is_err());
        let projected = project(&source(0), VALIDATOR_SLUGS[0]).unwrap();
        assert!(project(&projected, VALIDATOR_SLUGS[0]).is_err());
    }

    #[test]
    fn materialization_requires_exact_public_genesis_identity_bytes() {
        let network = identity();
        let canonical = format!("{network}\n");
        validate_generated_identity(canonical.as_bytes(), &network).unwrap();
        for changed in [
            network.to_string(),
            format!("{network}\r\n"),
            format!("{canonical}{canonical}"),
            format!("{}\n", hex::encode(network.as_bytes())),
            canonical.to_lowercase(),
            String::new(),
        ] {
            assert!(validate_generated_identity(changed.as_bytes(), &network).is_err());
        }
    }

    #[test]
    fn materialization_cli_requires_explicit_custody_and_canonical_identities() {
        #[derive(clap::Parser)]
        struct Command {
            #[command(flatten)]
            args: MaterializeValidatorConfig,
        }
        let arguments = vec![
            "materialize-validator-config".to_owned(),
            "--config-fd".to_owned(),
            "3".to_owned(),
            "--localnet-dir".to_owned(),
            "/generated".to_owned(),
            "--validator".to_owned(),
            VALIDATOR_SLUGS[0].to_owned(),
            "--network-id".to_owned(),
            identity().to_string(),
            "--genesis-file".to_owned(),
            "/installed/genesis.json".to_owned(),
            "--operator-public-key".to_owned(),
            operator().to_string(),
            "--torii-bind-address".to_owned(),
            "0.0.0.0:8080".to_owned(),
            "--output".to_owned(),
            "/private/output.toml".to_owned(),
        ];
        let parsed = <Command as clap::Parser>::try_parse_from(&arguments).unwrap();
        assert_eq!(parsed.args.validator, VALIDATOR_SLUGS[0]);
        assert_eq!(parsed.args.network_id, identity());
        assert_eq!(parsed.args.torii_bind_address, ([0, 0, 0, 0], 8080).into());
        assert!(parsed.args.trusted_proxy_ip.is_empty());
        let mut with_proxy = arguments.clone();
        with_proxy.extend(["--trusted-proxy-ip".to_owned(), "192.168.64.1".to_owned()]);
        let proxy = <Command as clap::Parser>::try_parse_from(with_proxy).unwrap();
        assert_eq!(
            proxy.args.trusted_proxy_ip,
            ["192.168.64.1".parse::<std::net::IpAddr>().unwrap()]
        );
        let full_arguments = ["iroha", "taira", "public-reset"]
            .into_iter()
            .map(str::to_owned)
            .chain(arguments.iter().cloned());
        let full = <crate::Args as clap::Parser>::try_parse_from(full_arguments)
            .expect("native command graph admits local descriptor custody");
        assert!(full.config_fd.is_none());
        crate::reject_irrelevant_taira_public_reset_globals(&full)
            .expect("local config descriptor is not a global client signer");
        for flag in (1..arguments.len()).step_by(2) {
            let mut missing = arguments.clone();
            missing.drain(flag..flag + 2);
            assert!(<Command as clap::Parser>::try_parse_from(missing).is_err());
        }
        for (index, bad) in [
            (2, "2"),
            (2, "65536"),
            (6, "taira-validator-5"),
            (8, "unchecked-network"),
            (12, "invalid-public-key"),
            (14, "0.0.0.0:0"),
            (14, "localhost:8080"),
            (14, "http://0.0.0.0:8080/"),
            (14, "0.0.0.0:08080"),
        ] {
            let mut changed = arguments.clone();
            changed[index] = bad.to_owned();
            assert!(<Command as clap::Parser>::try_parse_from(changed).is_err());
        }
    }
}
