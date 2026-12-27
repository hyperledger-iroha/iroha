//! Ceremony inputs on disk and a network that approves heads, for the publisher tests.
use super::{
    IssuerKeys, build_snapshot_from_config,
    head::{HeadConfig, TopologyEntry},
    issue::{EndpointRequest, IssueConfig, RelayIdentity, RelayRequest, issue},
};
use iroha_crypto::soranet::{certificate::PRIVATE_READ_ENDPOINT_TAG, puzzle::MIN_MEMORY_KIB};
use iroha_data_model::{
    NetworkId,
    asset::AssetDefinitionId,
    block::BlockHeader,
    parameter::{Parameter, Parameters},
    soranet::incentives::{RelayBondLedgerEntryV1, RelayBondPolicyV1},
    sumeragi_finality::{
        SumeragiFinalityCheckpoint, WorldStateElementKindV1, WorldStateSnapshotEntryV1,
        WorldStateSnapshotV1, ironwood_world_schema_v1, test_fixtures::NativeFinalityFixture,
        world_state_value_hash_v1,
    },
};
use iroha_model_base::domain::DomainId;
use rand::{SeedableRng as _, rngs::StdRng};
use sorafs_orchestrator::soranet::{
    DirectoryArchive, DirectoryEvidence, DirectoryHead, circuit::ReadPuzzle,
};
use std::path::{Path, PathBuf};

pub(super) fn write_json(path: &Path, value: &impl norito::json::JsonSerialize) {
    std::fs::write(path, norito::json::to_vec(value).unwrap()).unwrap();
}

/// An empty private directory with the inputs of three relays: `alpha` is a
/// guard and middle, `beta` a middle and `gamma` an exit.
pub(super) struct Ceremony {
    _tmp: tempfile::TempDir,
    pub(super) root: PathBuf,
    pub(super) rng: StdRng,
    pub(super) keys: IssuerKeys,
    pub(super) issue: IssueConfig,
}
impl Ceremony {
    pub(super) fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let mut rng = StdRng::seed_from_u64(7);
        let keys = IssuerKeys::generate(&mut rng).unwrap();
        let relays = [
            ("alpha", "8.8.8.8", &["entry", "middle"][..]),
            ("beta", "1.1.1.1", &["middle"]),
            ("gamma", "9.9.9.9", &["exit"]),
        ]
        .map(|(name, address, roles)| request(&root, (name, address), roles, &mut rng));
        Self {
            _tmp: tmp,
            root,
            rng,
            keys,
            issue: IssueConfig {
                valid_for_secs: 3600,
                relays: relays.into(),
            },
        }
    }

    /// Issue and build the snapshot dated `at_unix`.
    pub(super) fn build(&self, at_unix: i64) -> Vec<u8> {
        let input = self.root.join("relays.json");
        write_json(&input, &self.issue);
        let issued = issue(&input, &self.keys, at_unix).unwrap();
        for (name, bytes) in &issued.certificates {
            std::fs::write(self.root.join(name), bytes).unwrap();
        }
        let config = self.root.join("build.json");
        write_json(&config, &issued.build);
        let bundle = build_snapshot_from_config(&config).unwrap();
        bundle.snapshot.to_bytes().unwrap()
    }

    /// Evidence under which the three relays form exactly one path.
    pub(super) fn head_config(&self, network_id: NetworkId) -> HeadConfig {
        let asset = AssetDefinitionId::derive_from_components(
            DomainId::try_new("sora", "universal").unwrap(),
            "xor".parse().unwrap(),
        );
        let relays = self.issue.relays.iter().zip(1..).map(|(relay, index)| {
            let record: super::issue::RelayIdentityRecord =
                norito::json::from_slice(&std::fs::read(self.root.join(&relay.identity)).unwrap())
                    .unwrap();
            let mut relay_id = [0; 32];
            hex::decode_to_slice(&record.ed25519_hex, &mut relay_id).unwrap();
            let exit = relay.roles.iter().any(|role| role == "exit");
            TopologyEntry {
                relay_id_hex: record.ed25519_hex,
                operator: format!("operator-{index}"),
                hosting: format!("hosting-{index}"),
                asn: 64_000 + index,
                bond: exit.then(|| RelayBondLedgerEntryV1 {
                    relay_id,
                    bonded_amount: "20".parse().unwrap(),
                    bond_asset_id: asset.clone(),
                    bonded_since_unix: 1,
                    exit_capable: true,
                }),
            }
        });
        HeadConfig {
            network_id,
            read_puzzle: ReadPuzzle {
                memory_kib: MIN_MEMORY_KIB,
                time_cost: 1,
                lanes: 1,
                difficulty: 1,
                min_ttl_secs: 30,
                max_future_skew_secs: 300,
            },
            bonds: RelayBondPolicyV1 {
                minimum_exit_bond: "10".parse().unwrap(),
                bond_asset_id: asset.clone(),
                uptime_floor_per_mille: 900,
            },
            relays: relays.collect(),
        }
    }
}

/// A network that certifies one World for each committed parameter value.
pub(super) struct Network(NativeFinalityFixture);
impl Network {
    pub(super) fn start(at_unix: u64) -> Self {
        Self(NativeFinalityFixture::start_at(
            "publisher-test",
            at_unix * 1000,
        ))
    }

    pub(super) fn id(&self) -> NetworkId {
        self.0.network_id()
    }

    pub(super) fn archive(&self, path: &Path) -> DirectoryArchive {
        DirectoryArchive::open(path, self.id(), self.0.chain_id()).unwrap()
    }

    /// Commit the proposal in a block at `at_unix` and collect what a publisher
    /// distributes: the parameter as proposed, the head and the snapshot.
    pub(super) fn commit(
        &mut self,
        proposed: &super::head::HeadProposal,
        snapshot: &[u8],
        at_unix: u64,
    ) -> (SumeragiFinalityCheckpoint, DirectoryEvidence) {
        let mut parameters = Parameters::default();
        parameters.set_parameter(norito::json::from_str::<Parameter>(&proposed.parameter).unwrap());
        let world = WorldStateSnapshotV1 {
            schema_hash: ironwood_world_schema_v1(),
            entries: vec![WorldStateSnapshotEntryV1 {
                field_id: "world.parameters".into(),
                kind: WorldStateElementKindV1::Cell,
                key_hash: None,
                value_hash: world_state_value_hash_v1(&parameters).unwrap(),
            }],
        };
        let next = self.0.next_header();
        let header = BlockHeader::new(
            next.height(),
            next.prev_block_hash(),
            None,
            at_unix * 1000,
            0,
        );
        let block = self.0.block_with_submitted_work(header);
        self.0.certify_with_world_root(block, world.root().unwrap());
        let head = DirectoryHead::decode(&proposed.head).unwrap();
        let evidence = DirectoryEvidence::new(
            next.height().get(),
            &world,
            parameters,
            &head,
            snapshot.to_vec(),
        )
        .unwrap();
        (self.0.checkpoint(), evidence)
    }
}

fn request(
    root: &Path,
    (name, address): (&str, &str),
    roles: &[&str],
    rng: &mut StdRng,
) -> RelayRequest {
    let identity = RelayIdentity::generate(rng).unwrap();
    write_json(&root.join(format!("{name}.public.json")), &identity.record);
    let host = format!("{name}.example");
    let tls = rcgen::generate_simple_self_signed([host.clone()]).unwrap();
    std::fs::write(root.join(format!("{name}.crt")), tls.cert.pem()).unwrap();
    RelayRequest {
        name: name.to_owned(),
        identity: format!("{name}.public.json").into(),
        roles: roles.iter().map(ToString::to_string).collect(),
        guard_weight: 100,
        bandwidth_bytes_per_sec: 1_000_000,
        reputation_weight: 100,
        capabilities: vec!["kaigi-bridge".to_owned()],
        endpoints: vec![EndpointRequest {
            quic_multiaddr: format!("/ip4/{address}/udp/443/quic"),
            tls_server_name: host,
            tls_certificate: format!("{name}.crt").into(),
            priority: 1,
            tags: vec!["vpn".to_owned(), PRIVATE_READ_ENDPOINT_TAG.to_owned()],
        }],
    }
}
