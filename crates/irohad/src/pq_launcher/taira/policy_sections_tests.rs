//! The comparison over synthetic seats. Every key is derived from a fixed test seed.

use super::{super::seat_config::template, *};
use iroha_config::{
    node_config::{NodeFile, open_node_config},
    parameters::defaults,
};
use iroha_core::{
    kura::Kura,
    query::store::LiveQueryStore,
    state::{State, World},
};
use iroha_data_model::{
    account::AccountId,
    nexus::{AuditControls, JurisdictionSet, LaneCompliancePolicy, LaneCompliancePolicyId},
};
use iroha_model_base::{
    metadata::Metadata,
    topology::{DataSpaceId, LaneId},
};
use iroha_primitives::addr::SocketAddr;
use norito::codec::Encode as _;
use sha2::{Digest as _, Sha256};
use tempfile::TempDir;

/// The public staking terms that the original network's configuration still carries.
const CUSTODY: &str = "testQﾌDﾇSfWﾁrgｵNhﾌWqTtSGﾂﾋﾓﾛXﾋjｸ7ﾆm8Sd5ｵﾘfz1otRRｦxﾊﾄAﾂﾁﾄZBZNEﾜhG8R2K6";
const STAKE_ASSET: &str = "6TEAJqbb8oEPmLncoNiMRbLEK6tw";

/// The chain discriminant of the original network.
const DISCRIMINANT: u16 = 369;

/// What identifies the second data space of [`NETWORK_TABLES`].
const DATASPACE: [u8; 32] = [4; 32];

/// The tables that a seat of the original network has beside those of [`Seat::new`]: crypto
/// terms, and a second lane in a data space of its own that a module governs.
const NETWORK_TABLES: &str = r#"
[crypto]
allowed_signing = ["ed25519", "secp256k1", "bls_normal"]
[nexus.governance]
default_module = "parliament"
[nexus.governance.modules.parliament]
module_type = "parliament_sortition_jit"
[nexus.governance.modules.parliament.params]
approval_flow = "jit"
[nexus.governance.modules.council]
module_type = "council"
[nexus.routing_policy]
default_lane = 0
default_dataspace = "universal"
[[nexus.routing_policy.rules]]
lane = 1
dataspace = "dpn"
matcher.account = "*@dpn"
matcher.description = "a note"
[[nexus.lane_catalog]]
index = 0
alias = "core"
dataspace = "universal"
visibility = "public"
[[nexus.lane_catalog]]
index = 1
alias = "dpn"
dataspace = "dpn"
visibility = "restricted"
governance = "parliament"
[[nexus.dataspace_catalog]]
alias = "universal"
id = 0
fault_tolerance = 1
[[nexus.dataspace_catalog]]
alias = "dpn"
manifest_hash = "0404040404040404040404040404040404040404040404040404040404040404"
fault_tolerance = 1
"#;

/// One number in each of the five sources.
#[derive(Clone, Copy)]
struct Numbers {
    oracle: usize,
    gov: u32,
    nexus: u32,
    manifests: u32,
    compliance: u32,
}

const SHARED: Numbers = Numbers {
    oracle: 64,
    gov: 7_213,
    nexus: 31,
    manifests: 3,
    compliance: 1,
};

/// One seat: its configuration file, its manifest folder and its compliance folder.
struct Seat {
    home: TempDir,
    keys: [(String, String); 3],
    text: String,
}

impl Seat {
    /// A seat with its own keys, ports, folders and storage budget.
    fn new(seat: u8, numbers: Numbers) -> Self {
        let home = tempfile::tempdir().unwrap();
        let folder = |name: &str| {
            let path = home.path().join(format!("{name}-{seat}"));
            fs::create_dir(&path).unwrap();
            path
        };
        let manifests = folder("manifests");
        fs::write(
            manifests.join("default.manifest.json"),
            format!(
                r#"{{"lane":"default","version":1,"quorum":{}}}"#,
                numbers.manifests
            ),
        )
        .unwrap();
        let compliance = folder("compliance");
        let policy = policy(0, DataSpaceId::UNIVERSAL, numbers.compliance);
        fs::write(compliance.join("default.norito"), policy.encode()).unwrap();
        let keys = [
            key(100 + seat, Algorithm::BlsNormal),
            key(120 + seat, Algorithm::Ed25519),
            key(140 + seat, Algorithm::Ed25519),
        ];
        let address = |port: u16| {
            format!("127.0.0.1:{}", port + u16::from(seat))
                .parse::<SocketAddr>()
                .unwrap()
                .to_literal()
        };
        let text = format!(
            r#"chain = "00000000-0000-0000-0000-000000000000"
public_key = "{}"
private_key = "{}"
soranet_transport_public_key = "{}"
soranet_transport_private_key = "{}"
[network]
address = "{p2p}"
public_address = "{p2p}"
[torii]
address = "{}"
[genesis]
public_key = "{}"
expected_hash = "hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
[streaming]
identity_public_key = "{}"
identity_private_key = "{}"
[oracle]
history_depth = {}
[gov]
conviction_step_blocks = {}
[nexus]
lane_count = 1
[nexus.storage]
local_budget_bytes = {}
[nexus.staking]
max_validators = {}
[nexus.registry]
manifest_directory = '{}'
[nexus.compliance]
enabled = true
policy_dir = '{}'
"#,
            keys[0].0,
            keys[0].1,
            keys[1].0,
            keys[1].1,
            address(8080),
            keys[1].0,
            keys[2].0,
            keys[2].1,
            numbers.oracle,
            numbers.gov,
            4096 + u32::from(seat),
            numbers.nexus,
            manifests.display(),
            compliance.display(),
            p2p = address(1337),
        );
        let seat = Self { home, keys, text };
        seat.write(&seat.text);
        seat
    }

    /// A seat of the original network, with synthetic keys and validators.
    fn network(seat: u8) -> Self {
        let mut network = Self::new(seat, SHARED);
        let folder = |name: &str| network.home.path().join(format!("{name}-{seat}"));
        let manifests = folder("manifests");
        for lane in ["core", "dpn"] {
            fs::write(
                manifests.join(format!("{lane}.manifest.json")),
                manifest(lane),
            )
            .unwrap();
        }
        let cache = folder("cache");
        fs::create_dir(&cache).unwrap();
        fs::write(
            cache.join("governance_catalog.json"),
            r#"{"default_module":"parliament","modules":{"parliament":{"module_type":"parliament_sortition_jit","params":{"approval_flow":"jit"}}}}"#,
        )
        .unwrap();
        let governed = policy(1, DataSpaceId::from_hash(&DATASPACE), 1);
        fs::write(folder("compliance").join("dpn.norito"), governed.encode()).unwrap();

        let mut text = network.text.clone();
        for (from, to) in [
            (
                "chain = \"00000000-0000-0000-0000-000000000000\"\n",
                format!("chain = \"{TAIRA_CHAIN_ID_V1}\"\nchain_discriminant = {DISCRIMINANT}\n"),
            ),
            ("lane_count = 1\n", "lane_count = 2\n".to_owned()),
            (
                "[nexus.registry]\n",
                format!(
                    "[nexus.registry]\ncache_directory = '{}'\n",
                    cache.display()
                ),
            ),
            (
                "[nexus.staking]\n",
                format!(
                    "[nexus.staking]\nunbonding_delay_ms = 1814400000\n\
                     stake_asset_id = \"{STAKE_ASSET}\"\n\
                     stake_escrow_account_id = \"{CUSTODY}\"\n\
                     slash_sink_account_id = \"{CUSTODY}\"\n"
                ),
            ),
        ] {
            assert_eq!(text.matches(from).count(), 1, "{from}");
            text = text.replace(from, &to);
        }
        network.text = text + NETWORK_TABLES;
        network.write(&network.text);
        network
    }

    fn config(&self) -> PathBuf {
        self.home.path().join("live.toml")
    }

    fn write(&self, text: &str) {
        fs::write(self.config(), text).unwrap();
    }

    /// Replace one piece of the file, which must be there.
    fn change(&self, from: &str, to: &str) {
        assert!(self.text.contains(from));
        self.write(&self.text.replace(from, to));
    }

    /// Give one setting another value. A number in the path is a place in a list.
    fn set(&self, path: &str, value: &str) {
        let mut value: toml::Table = format!("new = {value}").parse().unwrap();
        let mut file = toml::Value::Table(self.text.parse().unwrap());
        let mut place = &mut file;
        for part in path.split('.') {
            place = match place {
                toml::Value::Array(list) => &mut list[part.parse::<usize>().unwrap()],
                toml::Value::Table(table) => table
                    .entry(part)
                    .or_insert_with(|| toml::Value::Table(toml::Table::new())),
                _ => panic!("{path} goes through a plain value"),
            };
        }
        *place = value.remove("new").unwrap();
        self.write(&toml::to_string(&file).unwrap());
    }

    fn output(&self) -> String {
        let (output, missing) = self.describe(None).unwrap();
        assert!(missing.is_empty(), "{missing:?}");
        output
    }

    /// Run the command for a node that is started in this folder.
    fn describe(&self, start: Option<&Path>) -> io::Result<(String, Vec<&'static str>)> {
        describe(&self.config(), start, "test build", &Renewal::default())
    }

    /// The node's own digest of everything that this file decides: its State computes it from
    /// the complete configuration, as at a start.
    fn node_digest(&self, state: &mut State) -> [u8; 32] {
        let table: toml::Table = fs::read_to_string(self.config()).unwrap().parse().unwrap();
        let config = complete(&table);
        let _literals = ChainDiscriminantGuard::enter(*config.common.chain_discriminant.value());
        let manifests = crate::freeze_lane_manifests_for_startup_replay(&config.nexus).unwrap();
        let compliance = crate::freeze_lane_compliance_for_startup_replay(&config.nexus).unwrap();
        state.set_oracle(config.oracle.clone());
        state.set_gov(config.gov.clone());
        state
            .execution_policy_digest_with_runtime_policies_v1(
                &config.nexus,
                &manifests,
                compliance.as_deref(),
            )
            .unwrap()
    }
}

/// What the node makes of the whole file.
fn complete(table: &toml::Table) -> Config {
    let mut config = Config::from_toml_source(TomlSource::inline(table.clone())).unwrap();
    SoraProfileSelection::from_table(table).apply(&mut config);
    config
}

fn node_state() -> State {
    State::new_for_testing(
        World::new(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    )
}

fn policy(lane: u32, dataspace_id: DataSpaceId, version: u32) -> LaneCompliancePolicy {
    LaneCompliancePolicy {
        id: LaneCompliancePolicyId::new(Hash::prehashed([1; 32])),
        version,
        lane_id: LaneId::new(lane),
        dataspace_id,
        jurisdiction: JurisdictionSet::default(),
        deny: Vec::new(),
        allow: Vec::new(),
        transfer_limits: Vec::new(),
        audit_controls: AuditControls::default(),
        metadata: Metadata::default(),
    }
}

/// One of the four validators: the account and the peer.
fn validator(seed: u8) -> (String, String) {
    let account = AccountId::new(key(seed, Algorithm::Ed25519).0.parse().unwrap());
    let account = account.to_i105_for_discriminant(DISCRIMINANT).unwrap();
    (account, key(seed, Algorithm::BlsNormal).0)
}

fn manifest(lane: &str) -> String {
    let validators = [60, 61, 62, 63].map(|seed| {
        let (account, peer) = validator(seed);
        format!(r#"{{"validator":"{account}","peer_id":"{peer}"}}"#)
    });
    format!(
        r#"{{"lane":"{lane}","governance":"parliament","version":1,"quorum":3,"validators":[{}]}}"#,
        validators.join(",")
    )
}

fn key(seed: u8, algorithm: Algorithm) -> (String, String) {
    let (public, private) = KeyPair::try_from_seed(vec![seed; 32], algorithm)
        .unwrap()
        .into_parts();
    let private = ExposedPrivateKey(private).try_to_multihash_string();
    (public.to_string(), private.unwrap())
}

/// Seats 1 to 3 with the shared numbers, and seat 4 with the given ones.
fn four(last: Numbers) -> Vec<String> {
    let mut seats: Vec<_> = (1..=3).map(|seat| Seat::new(seat, SHARED)).collect();
    seats.push(Seat::new(4, last));
    seats.iter().map(Seat::output).collect()
}

/// Run `policy-sections --compare` over files that hold these outputs.
fn compare(outputs: &[String]) -> io::Result<(String, bool)> {
    let folder = tempfile::tempdir().unwrap();
    let mut paths = Vec::new();
    for (seat, output) in outputs.iter().enumerate() {
        paths.push(folder.path().join(format!("seat-{seat}")));
        fs::write(&paths[seat], output).unwrap();
    }
    let request = Request {
        compare: Some(paths),
        node_directory: None,
        addresses: None,
        renewed_manifests: None,
        account_settings: false,
        old_addresses: None,
        config: None,
    };
    run(&request, "unused")
}

/// The accounts of the validators in [`manifest`], in the old and in the new form.
fn validators() -> Vec<[String; 2]> {
    [60, 61, 62, 63].map(template::account).into()
}

/// The converter's table for the custody account and the validators.
fn address_table(rows: &[[String; 2]]) -> String {
    let rows = rows.iter().map(|[old, new]| {
        let class = if *old == template::account(template::CUSTODY)[0] {
            "protocol"
        } else {
            "single"
        };
        format!("{old}\t{new}\t{class}\n")
    });
    format!("old\tnew\tclass\n{}", rows.collect::<String>())
}

/// A seat of the original network whose file and manifests have the old form of every account,
/// and the same seat in the new form.
fn before_and_after() -> [Seat; 2] {
    both_forms(1)
}

fn both_forms(number: u8) -> [Seat; 2] {
    let custody = template::account(template::CUSTODY);
    [0, 1].map(|form| {
        let mut seat = Seat::network(number);
        seat.text = seat.text.replace(CUSTODY, &custody[form]);
        seat.write(&seat.text);
        let folder = seat.home.path().join(format!("manifests-{number}"));
        for file in fs::read_dir(folder).unwrap() {
            let file = file.unwrap().path();
            let text = fs::read_to_string(&file).unwrap();
            let text = validators()
                .iter()
                .fold(text, |text, pair| text.replace(&pair[1], &pair[form]));
            fs::write(file, text).unwrap();
        }
        seat
    })
}

/// [`both_forms`], with both settings on one folder, as the template of the old release has them.
/// The folder then holds the governance catalog too.
fn with_one_folder(number: u8) -> [Seat; 2] {
    both_forms(number).map(|mut seat| {
        let [manifests, cache] =
            ["manifests", "cache"].map(|name| seat.home.path().join(format!("{name}-{number}")));
        let catalog = "governance_catalog.json";
        fs::rename(cache.join(catalog), manifests.join(catalog)).unwrap();
        let [from, to] =
            [&cache, &manifests].map(|folder| format!("cache_directory = '{}'", folder.display()));
        seat.text = template::replace_once(&seat.text, &from, &to);
        seat.write(&seat.text);
        seat
    })
}

/// The accounts of [`both_forms`]: the four validators and the custody account.
fn accounts_of_the_seats() -> Vec<[String; 2]> {
    let mut rows = validators();
    rows.push(template::account(template::CUSTODY));
    rows
}

/// What `sha256sum` says of the list that `sha256sum` writes for the manifests of a folder.
fn digest_of(folder: &Path) -> String {
    let list: String = accounts::manifests(folder)
        .unwrap()
        .iter()
        .map(|(name, text)| {
            let digest = Sha256::digest(text.as_ref().unwrap());
            format!("{}  {name}\n", hex::encode(digest))
        })
        .collect();
    hex::encode(Sha256::digest(list))
}

/// A request for one file, without an option.
fn request_for(seat: &Seat) -> Request {
    Request {
        compare: None,
        node_directory: None,
        addresses: None,
        renewed_manifests: None,
        account_settings: false,
        old_addresses: None,
        config: Some(seat.config()),
    }
}

/// Two outputs of one seat may name different folders, but they must hold the same digests.
fn assert_same_digests(left: &str, right: &str) {
    let digests = |output| parse_output(output).expect("an output").digests;
    assert_eq!(digests(left), digests(right));
}

fn text_of<T: std::fmt::Debug>(result: io::Result<T>) -> String {
    result.unwrap_err().to_string()
}

#[test]
fn seats_that_differ_in_keys_ports_and_storage_are_the_same() {
    assert_eq!(compare(&four(SHARED)).unwrap(), ("same\n".to_owned(), true));
}

#[test]
fn one_changed_number_names_exactly_its_section_and_no_value() {
    let changed = [
        Numbers {
            oracle: SHARED.oracle + 1,
            ..SHARED
        },
        Numbers {
            gov: SHARED.gov + 1,
            ..SHARED
        },
        Numbers {
            nexus: SHARED.nexus + 1,
            ..SHARED
        },
        Numbers {
            manifests: SHARED.manifests + 1,
            ..SHARED
        },
        Numbers {
            compliance: SHARED.compliance + 1,
            ..SHARED
        },
    ];
    for (section, numbers) in SECTIONS.into_iter().zip(changed) {
        // The whole text is the name of the section, so no value can be in it.
        assert_eq!(
            compare(&four(numbers)).unwrap(),
            (format!("{section}\n"), false)
        );
    }
}

/// Each row changes one setting of a seat of the original network. The command must name the
/// expected digests and no other, and it must name one exactly if the node's own digest moves.
/// So a digest that loses one of these fields fails here.
#[test]
fn the_names_follow_the_node_s_own_digest_setting_by_setting() {
    const ORACLE: &[&str] = &["state.oracle"];
    const GOV: &[&str] = &["state.gov"];
    const NEXUS: &[&str] = &["state.nexus"];
    const NEXUS_AND_COMPLIANCE: &[&str] = &["state.nexus", "state.lane_compliance"];
    const CRYPTO: &[&str] = &["config.crypto"];
    const LOCAL: &[&str] = &[];
    let account = format!("\"{CUSTODY}\"");
    let account = account.as_str();
    let rows = [
        ("oracle.history_depth", "65", ORACLE),
        ("oracle.reward_amount", "\"7\"", ORACLE),
        ("oracle.slash_receiver", account, ORACLE),
        ("oracle.dispute_bond_amount", "\"7\"", ORACLE),
        ("oracle.enact_sla_blocks", "49", ORACLE),
        ("oracle.cop_high_votes", "4", ORACLE),
        ("oracle.policy_jury_high_votes", "5", ORACLE),
        ("oracle.twitter_binding_min_ttl_ms", "300001", ORACLE),
        ("gov.conviction_step_blocks", "7214", GOV),
        ("gov.max_conviction", "7", GOV),
        ("gov.min_bond_amount", "\"151\"", GOV),
        ("gov.slash_receiver_account", account, GOV),
        ("gov.slash_double_vote_bps", "2501", GOV),
        ("gov.plain_voting_enabled", "false", GOV),
        ("gov.approval_threshold_q_den", "3", GOV),
        ("gov.window_span", "101", GOV),
        ("gov.fma_committee_size", "51", GOV),
        ("gov.viral_halt", "true", GOV),
        ("gov.viral_daily_budget", "\"1001\"", GOV),
        ("gov.sorafs_pin_policy.max_global_manifests", "999999", GOV),
        ("gov.sorafs_penalty.strike_threshold", "4", GOV),
        ("gov.sorafs_telemetry.max_window_gap_secs", "21601", GOV),
        ("nexus.lane_count", "3", NEXUS),
        ("nexus.lane_catalog.0.governance", "\"parliament\"", NEXUS),
        ("nexus.lane_catalog.1.shard_id", "7", NEXUS),
        ("nexus.lane_catalog.1.lane_type", "\"other\"", NEXUS),
        ("nexus.lane_catalog.1.visibility", "\"public\"", NEXUS),
        ("nexus.dataspace_catalog.1.fault_tolerance", "2", NEXUS),
        (
            "nexus.routing_policy.rules.0.matcher.account",
            "\"*@other\"",
            NEXUS,
        ),
        (
            "nexus.routing_policy.rules.0.matcher.instruction",
            "\"other\"",
            NEXUS,
        ),
        ("nexus.governance.default_module", "\"council\"", NEXUS),
        (
            "nexus.governance.modules.parliament.module_type",
            "\"other\"",
            NEXUS,
        ),
        (
            "nexus.governance.modules.parliament.params.approval_flow",
            "\"other\"",
            NEXUS,
        ),
        ("nexus.staking.max_validators", "32", NEXUS),
        (
            "nexus.staking.public_validator_mode",
            "\"admin_managed\"",
            NEXUS,
        ),
        ("nexus.staking.unbonding_delay_ms", "1814400001", NEXUS),
        ("nexus.staking.max_slash_bps", "9999", NEXUS),
        ("nexus.hf_shared_leases.drain_grace_ms", "5001", NEXUS),
        ("nexus.axt.slot_length_ms", "2", NEXUS),
        ("nexus.axt.replay_retention_slots", "129", NEXUS),
        ("nexus.fusion.floor_teu", "4001", NEXUS),
        ("nexus.autoscale.cooldown_blocks", "1234", NEXUS),
        ("nexus.commit.window_slots", "3", NEXUS),
        ("nexus.da.q_in_slot_total", "2049", NEXUS),
        ("nexus.da.audit.sample_size", "33", NEXUS),
        ("nexus.da.rotation.latency_decay", "0.5", NEXUS),
        ("nexus.compliance.audit_only", "false", NEXUS_AND_COMPLIANCE),
        ("nexus.compliance.enabled", "false", NEXUS_AND_COMPLIANCE),
        (
            "crypto.allowed_signing",
            "[\"ed25519\", \"bls_normal\"]",
            CRYPTO,
        ),
        ("crypto.sm2_distid_default", "\"other\"", CRYPTO),
        // No node commits to these, so the seats may differ in them.
        ("crypto.sm_intrinsics", "\"force-disable\"", LOCAL),
        ("gov.alias_frontier_telemetry", "false", LOCAL),
        ("gov.debug_trace_pipeline", "true", LOCAL),
        ("nexus.lane_catalog.1.description", "\"other\"", LOCAL),
        ("nexus.lane_catalog.1.metadata.note", "\"other\"", LOCAL),
        ("nexus.dataspace_catalog.1.description", "\"other\"", LOCAL),
        (
            "nexus.routing_policy.rules.0.matcher.description",
            "\"other\"",
            LOCAL,
        ),
        ("nexus.registry.poll_interval_ms", "12345", LOCAL),
        ("nexus.storage.local_budget_bytes", "9999", LOCAL),
    ];
    let seat = Seat::network(1);
    let mut state = node_state();
    let (output, node) = (seat.output(), seat.node_digest(&mut state));
    for (path, value, expected) in rows {
        seat.set(path, value);
        let names = differing(&[output.clone(), seat.output()]).unwrap();
        assert_eq!(names, expected, "{path}");
        let moved = seat.node_digest(&mut state) != node;
        assert_eq!(moved, !expected.is_empty(), "{path}");
    }
}

/// The same for the files that the configuration names.
#[test]
fn the_names_follow_the_node_s_own_digest_file_by_file() {
    let seat = Seat::network(1);
    let mut state = node_state();
    let (output, node) = (seat.output(), seat.node_digest(&mut state));
    let mut check = |file: &str, changed: &[u8], expected: &str| {
        let path = seat.home.path().join(file);
        let before = fs::read(&path).unwrap();
        fs::write(&path, changed).unwrap();
        let names = differing(&[output.clone(), seat.output()]).unwrap();
        assert_eq!(names, [expected], "{file}");
        assert_ne!(seat.node_digest(&mut state), node, "{file}");
        fs::write(&path, before).unwrap();
        assert_eq!(seat.output(), output, "{file}");
    };
    let governed = manifest("dpn");
    let ((account, peer), (other_account, other_peer)) = (validator(63), validator(64));
    let catalog = "cache-1/governance_catalog.json";
    let text = fs::read_to_string(seat.home.path().join(catalog)).unwrap();
    for (file, text, from, to) in [
        ("manifests-1/dpn.manifest.json", &governed, ":3", ":4"),
        (
            "manifests-1/dpn.manifest.json",
            &governed,
            account.as_str(),
            other_account.as_str(),
        ),
        (
            "manifests-1/dpn.manifest.json",
            &governed,
            peer.as_str(),
            other_peer.as_str(),
        ),
        (
            "manifests-1/dpn.manifest.json",
            &governed,
            "\"quorum\"",
            "\"protected_namespaces\":[\"pay\"],\"quorum\"",
        ),
        (catalog, &text, "\"jit\"", "\"other\""),
    ] {
        assert_eq!(text.matches(from).count(), 1, "{from}");
        check(
            file,
            text.replace(from, to).as_bytes(),
            "state.lane_manifests",
        );
    }
    let policy = || policy(1, DataSpaceId::from_hash(&DATASPACE), 1);
    let mut version = policy();
    version.version += 1;
    let mut retention = policy();
    retention.audit_controls.retention_ms += 1;
    for changed in [version, retention] {
        check(
            "compliance-1/dpn.norito",
            &changed.encode(),
            "state.lane_compliance",
        );
    }
}

#[test]
fn four_seats_of_the_network_agree_until_one_has_another_chain_or_other_crypto_terms() {
    let mut outputs: Vec<_> = (1..=4).map(|seat| Seat::network(seat).output()).collect();
    assert_eq!(compare(&outputs).unwrap(), ("same\n".to_owned(), true));
    let last = Seat::network(4);
    for (path, value, expected) in [
        (
            "chain",
            "\"00000000-0000-0000-0000-000000000000\"",
            "config.chain\n",
        ),
        (
            "crypto.allowed_signing",
            "[\"ed25519\", \"bls_normal\"]",
            "config.crypto\n",
        ),
    ] {
        last.set(path, value);
        outputs[3] = last.output();
        // The whole text is the name, so no value can be in it.
        assert_eq!(compare(&outputs).unwrap(), (expected.to_owned(), false));
    }

    // A file with address literals cannot have another discriminant, and the retired terms allow
    // no other default hash. So a seat without both shows that these are compared too.
    let mut outputs = four(SHARED);
    let last = Seat::new(4, SHARED);
    for (path, value, expected) in [
        ("chain_discriminant", "368", "config.chain\n"),
        ("crypto.default_hash", "\"other\"", "config.crypto\n"),
        ("crypto.sm2_distid_default", "\"other\"", "config.crypto\n"),
    ] {
        last.set(path, value);
        outputs[3] = last.output();
        assert_eq!(compare(&outputs).unwrap(), (expected.to_owned(), false));
    }
}

#[test]
fn a_lane_without_its_files_is_refused() {
    let seat = Seat::network(1);
    let refusal = || text_of(seat.describe(None));
    let file = |name: &str| seat.home.path().join(name);
    let governed = "a governed lane has no valid manifest in the configured folders";
    let lane = file("manifests-1/dpn.manifest.json");
    fs::write(
        &lane,
        manifest("dpn").replace("\"quorum\":3", "\"quorum\":5"),
    )
    .unwrap();
    assert_eq!(refusal(), governed);
    fs::remove_file(&lane).unwrap();
    assert_eq!(refusal(), governed);
    fs::write(&lane, manifest("dpn")).unwrap();

    let compliance = "the lane compliance policies cannot be loaded or miss a lane";
    let policy = file("compliance-1/dpn.norito");
    fs::write(&policy, "no policy").unwrap();
    assert_eq!(refusal(), compliance);
    fs::remove_file(&policy).unwrap();
    assert_eq!(refusal(), compliance);

    // The node does not start without these two folders either.
    fs::remove_dir_all(file("compliance-1")).unwrap();
    assert_eq!(refusal(), compliance);
    fs::remove_dir_all(file("manifests-1")).unwrap();
    assert_eq!(refusal(), governed);
}

/// The node starts without these folders and reads them as empty, so the command does the same.
/// It says so, because the folder may be there on the seat.
#[test]
fn a_missing_folder_that_the_node_can_do_without_is_named_and_counts_as_empty() {
    for (seat, folder, setting) in [
        (
            Seat::network(1),
            "cache-1",
            "nexus.registry.cache_directory",
        ),
        (
            Seat::new(1, SHARED),
            "manifests-1",
            "nexus.registry.manifest_directory",
        ),
    ] {
        let mut state = node_state();
        let complete = (seat.output(), seat.node_digest(&mut state));
        let folder = seat.home.path().join(folder);
        fs::remove_dir_all(&folder).unwrap();
        let (output, missing) = seat.describe(None).unwrap();
        let node = seat.node_digest(&mut state);
        assert_eq!(missing, [setting]);
        assert_eq!(
            differing(&[complete.0, output.clone()]).unwrap(),
            ["state.lane_manifests"]
        );
        assert_ne!(node, complete.1, "{setting}");
        fs::create_dir(&folder).unwrap();
        assert_eq!(
            (seat.output(), seat.node_digest(&mut state)),
            (output, node)
        );

        // Another user may see what this one cannot, so nothing is assumed here.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode));
            mode(0).unwrap();
            // The rights do not bind an administrator.
            let closed = fs::read_dir(&folder).is_err();
            let result = seat.describe(None);
            mode(0o700).unwrap();
            if closed {
                assert_eq!(
                    text_of(result),
                    format!(
                        "this user cannot list the folder of {setting}; run the command as the user of the node"
                    )
                );
            }
        }
    }
}

/// The repository's template has relative folders. They count from the folder in which the node
/// is started, and nothing else is assumed when nobody names it.
#[test]
fn the_folders_of_the_template_count_from_the_named_node_directory() {
    let template: toml::Table = include_str!("../../../../../configs/soranexus/taira/config.toml")
        .parse()
        .unwrap();
    let registry = &template["nexus"]["registry"];
    let [manifests, cache] = ["manifest_directory", "cache_directory"]
        .map(|name| registry[name].as_str().expect("the template sets both"));
    assert!(Path::new(manifests).is_relative() && Path::new(cache).is_relative());

    let mut seat = Seat::network(1);
    let expected = seat.output();
    let home = seat.home.path().to_path_buf();
    let start = home.join("state");
    for (from, to) in [("manifests-1", manifests), ("cache-1", cache)] {
        // Both settings may name one folder.
        let (from, to) = (home.join(from), start.join(to));
        fs::create_dir_all(&to).unwrap();
        for entry in fs::read_dir(&from).unwrap() {
            let entry = entry.unwrap();
            fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
        fs::remove_dir_all(&from).unwrap();
    }
    for (folder, relative) in [("manifests-1", manifests), ("cache-1", cache)] {
        let absolute = format!("'{}'", home.join(folder).display());
        assert_eq!(seat.text.matches(&absolute).count(), 1, "{folder}");
        seat.text = seat.text.replace(&absolute, &format!("'{relative}'"));
    }
    seat.write(&seat.text);

    let (output, missing) = seat.describe(Some(&start)).unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    assert_same_digests(&expected, &output);
    // The output says which folder was used.
    let line = format!("\nnode-directory {start:?}\n");
    assert!(output.contains(&line), "{output}");
    let unknown = |name: &str| {
        format!(
            "{name} is a relative folder, which the node reads from the folder in which it is started; name that one with --node-directory"
        )
    };
    assert_eq!(
        text_of(seat.describe(None)),
        unknown("nexus.registry.manifest_directory")
    );
    // A node that is started elsewhere finds no manifest for its governed lane.
    assert_eq!(
        text_of(seat.describe(Some(&home))),
        "a governed lane has no valid manifest in the configured folders"
    );
    for wrong in [PathBuf::from("state"), home.join("absent"), seat.config()] {
        assert_eq!(
            text_of(seat.describe(Some(&wrong))),
            "--node-directory must be the absolute path of a folder"
        );
    }

    // Each of the three settings is named, and only if the node reads it.
    let seat = Seat::network(1);
    for (path, value) in [
        ("nexus.registry.cache_directory", "'cache-1'"),
        ("nexus.compliance.policy_dir", "'compliance-1'"),
    ] {
        let expected = seat.output();
        seat.set(path, value);
        assert_eq!(text_of(seat.describe(None)), unknown(path));
        let (output, missing) = seat.describe(Some(seat.home.path())).unwrap();
        assert!(missing.is_empty(), "{path}: {missing:?}");
        assert_same_digests(&expected, &output);
        seat.write(&seat.text);
    }
    seat.set(
        "nexus.compliance",
        "{ enabled = false, policy_dir = 'compliance-1' }",
    );
    assert!(seat.describe(None).is_ok());
}

/// With an empty cache folder the node reads `governance_catalog.json` from its own working
/// directory. The command cannot look there, so equal outputs would prove nothing.
#[test]
fn an_empty_folder_setting_is_refused_by_name() {
    let seat = Seat::network(1);
    for setting in [
        "nexus.registry.manifest_directory",
        "nexus.registry.cache_directory",
        "nexus.compliance.policy_dir",
    ] {
        seat.set(setting, "''");
        for start in [None, Some(seat.home.path())] {
            assert_eq!(
                text_of(seat.describe(start)),
                format!("{setting} is empty; it must name a folder or be left out")
            );
        }
    }
}

#[test]
fn two_seats_with_one_node_directory_are_not_compared() {
    let relative = |number: u8, start: &str| {
        let seat = Seat::new(number, SHARED);
        let folder = seat.home.path().join(start);
        fs::create_dir_all(folder.join("manifests")).unwrap();
        seat.set("nexus.registry.manifest_directory", "'manifests'");
        let output = seat.describe(Some(&folder)).unwrap().0;
        // The folder of each fixture has a random name. Only its last part is of interest.
        output.replace(&format!("{folder:?}"), &format!("\"/srv/{start}\""))
    };
    let mut outputs: Vec<_> = (1..=4)
        .map(|seat| relative(seat, &format!("peer{seat}")))
        .collect();
    assert!(outputs[0].contains("\nnode-directory \"/srv/peer1\"\n"));
    assert_eq!(compare(&outputs).unwrap(), ("same\n".to_owned(), true));
    let twice = "two outputs were made with the same --node-directory, but each node has its own";
    let last = outputs[3].clone();
    outputs[3] = relative(4, "peer1");
    assert_eq!(text_of(compare(&outputs)), twice);
    // The same folder in other words.
    for spelling in ["/srv/peer1/", "/srv//peer1", "/srv/./peer1", "/srv/peer1/."] {
        outputs[3] = last.replace("/srv/peer4", spelling);
        assert_eq!(text_of(compare(&outputs)), twice, "{spelling}");
    }
    // Only the text is compared, so nobody has to run this on the machine of the seats.
    outputs[3] = last.replace("/srv/peer4", "/srv/peer4/../peer1");
    assert!(compare(&outputs).is_ok());
}

#[test]
fn the_node_directory_is_printed_as_it_was_given() {
    let seat = Seat::new(1, SHARED);
    let absolute = seat.home.path().join("manifests-1");
    seat.change(&format!("'{}'", absolute.display()), "'manifests-1'");
    // With a separator at its end.
    let given = seat.home.path().join("");
    let output = seat.describe(Some(&given)).unwrap().0;
    assert!(output.contains(&format!("\nnode-directory {given:?}\n")));
    assert!(output.contains("/\"\n"), "{output}");
}

/// The node's own functions read a relative folder from the working directory of the process. The
/// command reads the same files once it is told that directory.
#[cfg(unix)]
#[test]
fn a_relative_folder_is_the_one_that_the_node_reads() {
    let start = std::env::current_dir().unwrap();
    let up = "../".repeat(start.components().count() - 1);
    let mut seat = Seat::network(1);
    let mut state = node_state();
    let (output, node) = (seat.output(), seat.node_digest(&mut state));
    for setting in ["manifest_directory", "cache_directory", "policy_dir"] {
        let absolute = format!("{setting} = '/");
        assert_eq!(seat.text.matches(&absolute).count(), 1, "{setting}");
        seat.text = seat.text.replace(&absolute, &format!("{setting} = '{up}"));
    }
    seat.write(&seat.text);
    assert_eq!(seat.node_digest(&mut state), node);
    let (relative, missing) = seat.describe(Some(&start)).unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    assert_same_digests(&output, &relative);
}

#[test]
fn every_differing_section_is_named_in_the_order_of_the_output() {
    let numbers = Numbers {
        gov: SHARED.gov + 1,
        compliance: SHARED.compliance + 1,
        ..SHARED
    };
    assert_eq!(
        compare(&four(numbers)).unwrap().0,
        "state.gov\nstate.lane_compliance\n"
    );
}

#[test]
fn an_output_holds_names_and_digests_only() {
    let seat = Seat::new(1, SHARED);
    let output = seat.output();
    let lines = parse_output(&output).expect("only the documented lines");
    assert_eq!(
        (lines.build, lines.start, lines.digests.len()),
        ("test build", "unused", 7)
    );
    for (public, private) in &seat.keys {
        assert!(!output.contains(public.as_str()) && !output.contains(private.as_str()));
    }
}

#[test]
fn no_key_file_is_opened() {
    let seat = Seat::new(1, SHARED);
    let expected = seat.output();
    let mut text = seat.text.clone();
    for (index, setting) in [
        "\nprivate_key",
        "\nsoranet_transport_private_key",
        "\nidentity_private_key",
    ]
    .into_iter()
    .enumerate()
    {
        let file = seat.home.path().join(format!("{index}.key"));
        fs::write(&file, "not a key").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&file, fs::Permissions::from_mode(0)).unwrap();
        }
        let inline = format!("{setting} = \"{}\"", seat.keys[index].1);
        assert!(text.contains(&inline));
        text = text.replace(&inline, &format!("{setting}_file = '{}'", file.display()));
    }
    seat.write(&text);

    // The node itself opens these files, and fails.
    let options = NodeConfigOptions { sora: true };
    let node = open_node_config(NodeFile::Path(seat.config()), options).unwrap();
    assert!(node.read().unwrap().0.parse().is_err());
    assert_eq!(seat.output(), expected);
}

#[test]
fn the_digests_are_those_of_the_complete_configuration() {
    let seat = Seat::new(1, SHARED);
    let table: toml::Table = seat.text.parse().unwrap();
    let complete = complete(&table);
    let reduced = node_view(&seat.config(), &table, &POLICIES).unwrap();
    let plain = node_view(&seat.config(), &table, &NETWORK).unwrap();
    assert_eq!(
        digests(&complete, &plain).unwrap(),
        digests(&reduced, &plain).unwrap()
    );
}

#[test]
fn an_omitted_setting_counts_as_its_default() {
    let numbers = Numbers {
        oracle: defaults::oracle::history_depth().get(),
        ..SHARED
    };
    let seat = Seat::new(1, numbers);
    let written = seat.output();
    seat.change(
        &format!("[oracle]\nhistory_depth = {}\n", numbers.oracle),
        "",
    );
    assert_eq!(seat.output(), written);
    seat.change(&format!("conviction_step_blocks = {}\n", SHARED.gov), "");
    assert_eq!(differing(&[seat.output(), written]).unwrap(), ["state.gov"]);
}

#[test]
fn the_retired_staking_terms_of_the_original_network_are_compared() {
    let output = |delay: u32| {
        let seat = Seat::new(1, SHARED);
        let text = seat
            .text
            .replace(
                "[network]",
                &format!("chain_discriminant = {DISCRIMINANT}\n[network]"),
            )
            .replace(
                "[nexus.staking]\n",
                &format!(
                    "[nexus.staking]\nunbonding_delay_ms = {delay}\n\
                     stake_asset_id = \"{STAKE_ASSET}\"\n\
                     stake_escrow_account_id = \"{CUSTODY}\"\n\
                     slash_sink_account_id = \"{CUSTODY}\"\n"
                ),
            );
        seat.write(&(text + "[crypto]\nallowed_signing = [\"ed25519\"]\n"));
        seat.output()
    };
    let delay = 1_814_400_000;
    assert!(
        differing(&[output(delay), output(delay)])
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        differing(&[output(delay), output(delay + 1)]).unwrap(),
        ["state.nexus"]
    );
}

#[test]
fn a_refusal_names_no_value() {
    let seat = Seat::new(1, SHARED);
    let refusal = |from: &str, to: &str| {
        seat.change(from, to);
        text_of(seat.describe(None))
    };
    let policy = "the node refuses a policy setting; its --check-config says which";
    assert_eq!(refusal("[gov]\n", "[gov]\nsurprise = 98765\n"), policy);
    assert_eq!(
        refusal("max_validators = 31", "max_validators = 98765"),
        policy
    );
    assert_eq!(
        refusal("manifest_directory = '", "manifest_directory = 'relative"),
        "nexus.registry.manifest_directory is a relative folder, which the node reads from the folder in which it is started; name that one with --node-directory"
    );
    assert_eq!(
        refusal("compliance-1'", "surprise'"),
        "the lane compliance policies cannot be loaded or miss a lane"
    );
    assert_eq!(
        refusal("\npublic_key = ", "\nother_key = "),
        "public_key is missing or invalid"
    );
    assert_eq!(
        refusal("chain = ", "extends = '98765.toml'\nchain = "),
        "the file uses `extends` or a profile"
    );
    assert_eq!(
        refusal("[gov]\n", "[gov\n"),
        "the file is missing, too large, a link or not TOML"
    );
}

#[test]
fn the_comparison_takes_only_outputs_of_one_build_and_each_seat_once() {
    let foreign = "one of the files is no policy-sections output";
    let outputs = four(SHARED);
    let good = outputs[3].clone();
    let with = |last: String| text_of(compare(&[&outputs[..3], &[last]].concat()));
    assert_eq!(
        with(good.replace("test build", "other build")),
        "the outputs come from different builds"
    );
    assert_eq!(with(outputs[0].clone()), "two outputs come from one seat");
    assert_eq!(with(String::new()), foreign);
    assert_eq!(with(good.clone() + "state.other 00\n"), foreign);
    assert_eq!(with(good.replace(HEADER, "policy-sections v2")), foreign);
    assert_eq!(with(good.replace("state.gov ", "state.gov  ")), foreign);
    assert_eq!(with(good.trim_end().to_owned()), foreign);
    assert_eq!(with(good.replace(" unused\n", " /srv/peer1\n")), foreign);
    assert_eq!(with("x".repeat(5000)), foreign);

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("seat");
    fs::write(&path, &good).unwrap();
    assert_eq!(
        text_of(read_outputs(&[path.clone(), path])),
        "one output is named twice"
    );
}

#[test]
fn the_command_line_takes_one_file_or_four_outputs() {
    let parse = |arguments: &[&str]| {
        Request::try_parse_from(std::iter::once(&"policy-sections").chain(arguments))
    };
    let alone = parse(&["live.toml"]).unwrap();
    assert!(alone.compare.is_none() && alone.node_directory.is_none());
    assert!(
        parse(&["--node-directory", "/srv/seat", "live.toml"]).is_ok_and(|request| {
            request.node_directory.as_deref() == Some(Path::new("/srv/seat"))
        })
    );
    assert!(parse(&["--node-directory", "/srv/seat"]).is_err());
    assert!(
        parse(&["--compare", "1", "2", "3", "4"]).is_ok_and(|request| {
            request.config.is_none() && request.compare.is_some_and(|outputs| outputs.len() == 4)
        })
    );
    assert!(parse(&[]).is_err());
    assert!(parse(&["--compare", "1", "2", "3"]).is_err());
    assert!(parse(&["--compare", "1", "2", "3", "4", "live.toml"]).is_err());
    assert!(parse(&["--node-directory", "/", "--compare", "1", "2", "3", "4"]).is_err());

    // A wrong line is not repeated: a secret may have been pasted into it.
    let answer = |last: &str| {
        let line = ["policy-sections", "live.toml", last].map(OsString::from);
        arguments::<Request>("policy-sections", line).err()
    };
    let wrong = "Invalid arguments. See iroha3d_taira policy-sections --help".to_owned();
    assert_eq!(answer("--secret"), Some((wrong, false)));
    // The help says what the folder is, because the command never guesses it.
    let help = answer("--help").filter(|(_, asked)| *asked).unwrap().0;
    for part in ["--compare", "--node-directory", "WorkingDirectory"] {
        assert!(help.contains(part), "{part}");
    }
}

#[test]
fn the_old_files_with_the_table_give_the_outputs_of_the_new_ones() {
    let [old, new] = before_and_after();
    let expected = new.output();
    let table = old.home.path().join("addresses.tsv");
    let mut rows = validators();
    rows.push(template::account(template::CUSTODY));
    fs::write(&table, address_table(&rows)).unwrap();
    let staking = "nexus.staking.slash_sink_account_id, nexus.staking.stake_escrow_account_id";
    let refusal = |request: &Request| {
        let text = text_of(run(request, "test build"));
        for literal in rows.concat() {
            assert!(!text.contains(&literal), "{text}");
        }
        text
    };

    let mut request = request_for(&old);
    assert_eq!(
        refusal(&request),
        format!(
            "accounts are in the form of the old release; name the converter's table with --addresses: {staking}"
        )
    );
    request.addresses = Some(table.clone());
    assert_eq!(
        refusal(&request),
        "nexus.registry.manifest_directory: a lane manifest has an address of the old release; give --addresses and --renewed-manifests"
    );
    let copy = old.home.path().join("renewed");
    request.renewed_manifests = Some(copy.clone());
    let manifests =
        |seat: &Seat, folder: &str| accounts::manifests(&seat.home.path().join(folder)).unwrap();
    let untouched = manifests(&old, "manifests-1");
    let (output, _) = run(&request, "test build").unwrap();
    assert_same_digests(&output, &expected);
    assert_eq!(output.lines().count(), expected.lines().count());

    // The copies are those of the new seat, and the old folder stays for a rollback.
    assert_eq!(manifests(&old, "renewed"), manifests(&new, "manifests-1"));
    assert_eq!(manifests(&old, "renewed.cache"), manifests(&new, "cache-1"));
    assert_eq!(manifests(&old, "manifests-1"), untouched);
    assert_ne!(untouched, manifests(&old, "renewed"));
    // A second run finds them there. It changes nothing and gives the same output.
    assert_eq!(run(&request, "test build").unwrap().0, output);
    assert_eq!(manifests(&old, "renewed"), manifests(&new, "manifests-1"));
    assert_eq!(manifests(&old, "renewed.cache"), manifests(&new, "cache-1"));

    // The new file with the copied folder needs no option.
    let of_folder = |folder: &Path| folder.display().to_string();
    let folder = new.home.path().join("manifests-1");
    new.change(&of_folder(&folder), &of_folder(&copy));
    assert_same_digests(&new.output(), &expected);

    // An account that the converter does not know.
    fs::write(&table, address_table(&rows[1..])).unwrap();
    request.renewed_manifests = Some(old.home.path().join("other"));
    assert!(
        refusal(&request)
            .ends_with("it holds an address that is not in the address table or cannot be read")
    );
    fs::write(&table, address_table(&rows[..4])).unwrap();
    assert_eq!(
        refusal(&request),
        format!("the address table does not have the account in this setting: {staking}")
    );
    assert!(!old.home.path().join("other").exists());
}

/// The policy file is shared and names one path. So one folder must do for all seats.
// The path is compared as the command prints it.
#[allow(clippy::unnecessary_debug_formatting)]
#[test]
fn one_new_folder_stands_for_both_settings_and_for_every_seat() {
    let home = tempfile::tempdir().unwrap();
    let rows = accounts_of_the_seats();
    let renew = |seat: &Seat, rows: &[[String; 2]], folder: &str| {
        let table = home.path().join("addresses.tsv");
        fs::write(&table, address_table(rows)).unwrap();
        let target = home.path().join(folder);
        let renewal = Renewal {
            addresses: Some(Addresses::read(&table)?),
            manifests: Some(&target),
            ..Renewal::default()
        };
        let (output, _) = describe(&seat.config(), None, "test build", &renewal)?;
        Ok::<_, io::Error>((output, renewal.done.take()))
    };
    let [[first, new], [second, _]] = [1, 2].map(with_one_folder);
    let folder = fs::canonicalize(home.path()).unwrap().join("renewed");
    let own = new.home.path().join("manifests-1");
    let lines = |state: &str| {
        let digest = digest_of(&own);
        ["manifest", "cache"].map(|name| {
            format!(
                "renewed nexus.registry.{name}_directory -> {folder:?} ({state}, sha256 {digest})"
            )
        })
    };

    let (output, done) = renew(&first, &rows, "renewed").unwrap();
    assert_same_digests(&output, &new.output());
    assert_eq!(done, lines("written"));
    let written = accounts::manifests(&folder).unwrap();
    assert_eq!(written.len(), 4);
    assert_eq!(written, accounts::manifests(&own).unwrap());
    let (other, done) = renew(&second, &rows, "renewed").unwrap();
    assert_same_digests(&other, &output);
    assert_eq!(done, lines("same"));
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 2);

    // One byte, one file more, one file less, on either side.
    let refused = |what: &str| {
        let text = text_of(renew(&second, &rows, "renewed"));
        let start = "nexus.registry.manifest_directory: the new folder \"renewed\": it is there and does not hold exactly";
        assert!(text.starts_with(start), "{what}: {text}");
    };
    for file in [
        folder.join("core.manifest.json"),
        second.home.path().join("manifests-2/core.manifest.json"),
    ] {
        let text = fs::read_to_string(&file).unwrap();
        let longer = format!("{text} ");
        fs::write(&file, &longer).unwrap();
        refused("one byte");
        assert_eq!(fs::read_to_string(&file).unwrap(), longer);
        fs::remove_file(&file).unwrap();
        refused("a file less");
        fs::write(&file, text).unwrap();
    }
    let more = folder.join("note");
    fs::write(&more, "").unwrap();
    refused("a file more");
    fs::remove_file(more).unwrap();
    assert_eq!(renew(&second, &rows, "renewed").unwrap().1, lines("same"));

    // A new address that the converter does not know is no reason to refuse, but it is named.
    let [old, new] = &rows[0];
    let manifests = second.home.path().join("manifests-2");
    for file in ["core.manifest.json", "dpn.manifest.json"].map(|name| manifests.join(name)) {
        let text = fs::read_to_string(&file).unwrap();
        fs::write(&file, template::replace_once(&text, old, new)).unwrap();
    }
    let (_, done) = renew(&second, &rows[1..], "other").unwrap();
    let named: Vec<_> = done
        .iter()
        .filter(|line| line.starts_with("not-in-table "))
        .collect();
    assert_eq!(
        named,
        [
            "not-in-table nexus.registry.manifest_directory/\"core.manifest.json\"",
            "not-in-table nexus.registry.manifest_directory/\"dpn.manifest.json\"",
            "not-in-table nexus.registry.cache_directory/\"core.manifest.json\"",
            "not-in-table nexus.registry.cache_directory/\"dpn.manifest.json\"",
        ]
    );
}

/// With a converted copy the digests of a file that names an old folder would look right, and no
/// node would start with it.
#[test]
fn a_finished_file_that_names_an_old_folder_gets_no_new_one_here() {
    let [old, new] = with_one_folder(1);
    let table = old.home.path().join("addresses.tsv");
    fs::write(&table, address_table(&accounts_of_the_seats())).unwrap();
    let mut request = request_for(&new);
    request.addresses = Some(table);
    request.renewed_manifests = Some(old.home.path().join("renewed"));
    for name in ["manifest_directory", "cache_directory"] {
        let [from, to] = [&new, &old].map(|seat| {
            let folder = seat.home.path().join("manifests-1");
            format!("{name} = '{}'", folder.display())
        });
        new.change(&from, &to);
        assert_eq!(
            text_of(new.describe(None)),
            format!(
                "nexus.registry.{name}: a lane manifest there has an address of the old release; this setting must name the new folder, so correct policy.toml"
            )
        );
        assert_eq!(
            text_of(run(&request, "test build")),
            "the file has no genesis.file and no address of the old release, so seat-config has written it; read it as it is, without a table and without a new folder"
        );
    }
    assert!(!old.home.path().join("renewed").exists());
}

#[test]
fn a_finished_file_must_name_the_folder_that_was_made_from_the_old_one() {
    let [old, new] = with_one_folder(1);
    let path = |name: &str| old.home.path().join(name);
    let text_at = |name: &str| path(name).to_str().unwrap().to_owned();
    fs::write(
        path("addresses.tsv"),
        address_table(&accounts_of_the_seats()),
    )
    .unwrap();
    let mut request = request_for(&old);
    request.addresses = Some(path("addresses.tsv"));
    request.renewed_manifests = Some(path("renewed"));
    let (output, _) = run(&request, "test build").unwrap();
    fs::write(path("sections"), &output).unwrap();
    let finished = |folders: [Option<&str>; 2]| {
        let mut table: toml::Table = new.text.parse().unwrap();
        let registry = table
            .get_mut("nexus")
            .and_then(|nexus| nexus.get_mut("registry"))
            .and_then(toml::Value::as_table_mut)
            .unwrap();
        for (name, folder) in ["manifest_directory", "cache_directory"]
            .into_iter()
            .zip(folders)
        {
            registry.remove(name);
            if let Some(folder) = folder {
                registry.insert(name.to_owned(), folder.into());
            }
        }
        table
    };
    let given = path("sections");
    let check = |table: &toml::Table, given: Option<&Path>| {
        check_folders(Path::new("live.toml"), table, given)
    };
    let renewed = text_at("renewed");
    let folder = renewed.as_str();
    let right = finished([Some(folder); 2]);

    let said = check(&right, Some(&given)).unwrap();
    let digest = digest_of(&path("renewed"));
    let start = format!(
        "MANIFESTS: {folder:?} of nexus.registry.manifest_directory and nexus.registry.cache_directory has 4 manifests, sha256 {digest}. The folder: "
    );
    assert!(said[0].starts_with(&start), "{}", said[0]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let owner = format!("owner {},", fs::metadata(path("sections")).unwrap().uid());
        assert_eq!(said[0].matches(&owner).count(), 2, "{}", said[0]);
        assert!(said[0].contains("mode 700. The manifests: "), "{}", said[0]);
        assert!(said[0].ends_with("mode 600"), "{}", said[0]);
    }
    let command = format!(
        "sudo -u USER sh -c 'export LC_ALL=C; cd \"$1\" && sha256sum -- *.json | sha256sum' sh '{folder}'. The answer must begin with {digest}"
    );
    assert!(said[1].starts_with("MANIFESTS-USER: ") && said[1].ends_with(&command));
    assert_eq!(said.len(), 2);

    // Nobody knows the old file's folder without its output. A node without a folder needs none.
    assert_eq!(
        text_of(check(&right, None)),
        "the policy file names a folder for lane manifests; name what policy-sections printed for this seat's old file with --sections"
    );
    assert!(check(&finished([None; 2]), None).unwrap().is_empty());
    assert_eq!(
        text_of(check(&finished([None; 2]), Some(&given))),
        "a governed lane has no valid manifest in the configured folders"
    );
    let [old_folder, nothing] = ["manifests-1", "nothing"].map(text_at);
    for (place, name) in ["manifest_directory", "cache_directory"]
        .into_iter()
        .enumerate()
    {
        let with = |other: &str| {
            let mut folders = [Some(folder); 2];
            folders[place] = Some(other);
            let text = text_of(check(&finished(folders), Some(&given)));
            text.strip_prefix("nexus.registry.")
                .and_then(|text| text.strip_prefix(name))
                .unwrap_or_else(|| panic!("{text}"))
                .to_owned()
        };
        assert_eq!(
            with("renewed"),
            " is no absolute path; all seats read one folder, so policy.toml must name it by its absolute path"
        );
        assert!(
            with(&nothing).starts_with(": this user cannot read the folder, or it is not there")
        );
        assert_eq!(
            with(&old_folder),
            ": a lane manifest there has an address of the old release; this setting must name the new folder, so correct policy.toml"
        );
    }

    // Everything that the State root depends on is compared before the file is replaced.
    let another = |sections: &str| {
        format!(
            "the finished file gives another digest than --sections has for {sections}; correct policy.toml"
        )
    };
    // The node reads the governance catalog from the cache folder only.
    assert_eq!(
        text_of(check(&finished([Some(folder), None]), Some(&given))),
        another("state.lane_manifests")
    );
    let mut other = right.clone();
    let gov = other.get_mut("gov").and_then(toml::Value::as_table_mut);
    gov.unwrap()
        .insert("conviction_step_blocks".to_owned(), 7_214_i64.into());
    assert_eq!(text_of(check(&other, Some(&given))), another("state.gov"));
    let file = path("renewed/dpn.manifest.json");
    let text = fs::read_to_string(&file).unwrap();
    let changed = template::replace_once(&text, "\"quorum\":3", "\"quorum\":4");
    fs::write(&file, changed).unwrap();
    assert_eq!(
        text_of(check(&right, Some(&given))),
        another("state.lane_manifests")
    );
    fs::write(&file, text).unwrap();

    fs::write(&given, Seat::network(2).output()).unwrap();
    assert_eq!(
        text_of(check(&right, Some(&given))),
        "the output of --sections belongs to another seat"
    );
    fs::write(&given, "policy-sections v1\n").unwrap();
    assert_eq!(
        text_of(check(&right, Some(&given))),
        "one of the files is no policy-sections output"
    );
    fs::write(&given, &output).unwrap();
    assert_eq!(check(&right, Some(&given)).unwrap(), said);
}

/// Accounts can also stand in files that no command converts.
#[test]
fn files_with_accounts_that_nobody_converts_are_named() {
    let survey = |text: &str| accounts::survey(&text.parse().unwrap());
    let compliance = "[nexus.compliance]\npolicy_dir = \"/srv/compliance\"\n";
    let relay = "[[amx_relay.routes]]\naccount_config = \"/srv/account.toml\"\n";
    let on = format!("{compliance}enabled = true\n");
    assert_eq!(
        survey(&format!("{on}{relay}")),
        "account-settings v1\nnot-converted amx_relay.routes[].account_config\n\
         not-converted nexus.compliance.policy_dir\n"
    );
    // The node does not read the folder then.
    assert_eq!(survey(compliance), "account-settings v1\n");
}

#[test]
fn the_account_settings_are_named_without_a_value_and_listed_for_the_converter() {
    let [old, new] = before_and_after();
    let list = old.home.path().join("old-addresses");
    let mut request = request_for(&old);
    request.account_settings = true;
    request.old_addresses = Some(list.clone());
    let (text, _) = run(&request, "test build").unwrap();
    let expected = |form: &str| {
        format!(
            "account-settings v1\n{form} nexus.staking.slash_sink_account_id\n\
             {form} nexus.staking.stake_escrow_account_id\n\
             other nexus.routing_policy.rules[].matcher.account\n"
        )
    };
    let files = |form: &str| {
        format!(
            "other nexus.registry.manifest_directory/\"default.manifest.json\"\n\
             {form} nexus.registry.manifest_directory/\"dpn.manifest.json\"\n\
             other nexus.registry.cache_directory/\"governance_catalog.json\"\n"
        )
    };
    let lines = |text: &str| -> BTreeSet<String> { text.lines().map(str::to_owned).collect() };
    let wanted = lines(&(expected("old") + &files("old")));
    assert!(wanted.is_subset(&lines(&text)), "{text}");
    assert!(!text.contains("test"), "{text}");
    for key in &old.keys {
        assert!(!text.contains(&key.1), "{text}");
    }
    let mut addresses: Vec<_> = validators().into_iter().map(|[old, _]| old).collect();
    addresses.push(template::account(template::CUSTODY)[0].clone());
    addresses.sort();
    let listed = fs::read_to_string(&list).unwrap();
    assert_eq!(listed, addresses.join("\n") + "\n");
    // The list is never replaced.
    assert!(run(&request, "test build").is_err());

    let mut request = request_for(&new);
    request.account_settings = true;
    let list = new.home.path().join("old-addresses");
    request.old_addresses = Some(list.clone());
    let (text, _) = run(&request, "test build").unwrap();
    let wanted = lines(&(expected("new") + &files("other")));
    assert!(wanted.is_subset(&lines(&text)), "{text}");
    assert_eq!(fs::read_to_string(list).unwrap(), "");

    // The folder of the node decides what a relative setting names.
    let relative = "[nexus.registry]\nmanifest_directory = \"manifests-1\"\n";
    new.write(relative);
    request.old_addresses = None;
    assert_eq!(
        run(&request, "test build").unwrap().0,
        "account-settings v1\nunread nexus.registry.manifest_directory\n"
    );
    request.node_directory = Some(new.home.path().to_owned());
    let (text, _) = run(&request, "test build").unwrap();
    assert!(text.contains("other nexus.registry.manifest_directory/\"dpn.manifest.json\"\n"));
}
