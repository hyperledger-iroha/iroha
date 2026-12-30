//! Separate execution and Stock witness custody per process. The test owns
//! transport and public approvals. It never opens a validator's signing key.
use super::super::*;
use super::Window;
use std::collections::BTreeMap;

pub(super) struct Homes {
    pub(super) deployment: Deployment,
    pub(super) window: Window,
    pub(super) live_approvals: bool,
    schema: [u8; 32],
    initial: Vec<PublicKey>,
    successor: Vec<PublicKey>,
    approved: Vec<u8>,
}

impl Homes {
    pub(super) fn root(&self, index: usize) -> &PrivateDirectory {
        &self.deployment.roots[index]
    }
    pub(super) fn initial_keys(&self) -> &[PublicKey] {
        &self.initial
    }
    pub(super) fn successor_keys(&self) -> &[PublicKey] {
        &self.successor
    }

    pub(super) fn commission(
        network: &Network,
        window: Window,
        schema: [u8; 32],
        first: u64,
        live_approvals: bool,
    ) -> Result<Self> {
        ensure!(network.validators().len() == 4 && network.committee_validators().len() == 4);
        let mut deployment =
            Deployment::commission(network, schema, first..=window.boundary(), Schedule::PqNpos)?;
        let pins = deployment
            .policy
            .read("pins.norito", StockFinalityPolicyV1::MAX_POLICY_BYTES)?;
        let frame = deployment
            .policy
            .read("policy.norito", StockFinalityPolicyV1::MAX_POLICY_BYTES)?;
        let original: StockFinalityPolicyV1 = norito::decode_canonical_with_limits(
            &frame,
            norito::canonical_decode_limits(frame.len()),
        )?;
        let daemon = executable("TEST_NETWORK_BIN_IROHAD", "iroha3d_pq")?;
        let mut next = BTreeMap::new();
        for peer in network.committee_validators() {
            let root = Deployment::enroll(
                peer,
                &deployment.cli,
                &daemon,
                &network.network_id().to_string(),
                &stock_genesis::authority().public_key().to_string(),
            )?;
            let bytes = root.open_child("export")?.read("enrollment.norito", 8192)?;
            let (native, execution): (PublicKey, PublicKey) = norito::decode_canonical_with_limits(
                &bytes,
                norito::canonical_decode_limits(bytes.len()),
            )?;
            ensure!(peer.bls_public_key() == Some(&native) && peer.id().public_key() == &native);
            ensure!(next.insert(peer.id(), execution).is_none());
            root.write_atomic("pins.norito", &pins, PublishMode::CreateNew)?;
            deployment.roots.push(root);
        }
        let successor = next.values().cloned().collect();
        let seats = next
            .into_iter()
            .map(|(peer, key)| (peer.public_key().clone(), key))
            .collect::<Vec<_>>();
        let approved = norito::encode_canonical(&BTreeMap::from([(window.boundary(), seats)]))?;
        // The live-approval drill withholds three assignments until the
        // boundary. For a browser race every operator approves up front.
        let withheld = if live_approvals { 3 } else { 0 };
        for root in &deployment.roots[withheld..] {
            root.write_atomic("transitions.norito", &approved, PublishMode::CreateNew)?;
        }
        Ok(Self {
            deployment,
            window,
            live_approvals,
            schema,
            initial: original.initial_keys,
            successor,
            approved,
        })
    }

    pub(super) async fn replicate(&self, first: u64, last: u64) -> Result<()> {
        ensure!(2 <= first && first <= last && last <= self.window.last());
        let roots = &self.deployment.roots;
        let script = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/native_game_sessions/stock/operator/votes.py");
        let network = self.deployment.network;
        if first < self.window.boundary() {
            Deployment::relay(
                script.clone(),
                network,
                roots.iter(),
                first,
                last.min(self.window.boundary() - 1),
            )
            .await?;
        }
        if (first..=last).contains(&self.window.boundary()) {
            ensure!(
                self.live_approvals,
                "preapproved race uses entry replication at handoff"
            );
            // Only install the local approval after the original freeze and
            // opening are archived. No key plan can arrive over the relay.
            for root in &roots[..3] {
                let output = root.open_child("export")?.open_child("archive")?;
                PqArchivedDecisionV1::read(output.path(), self.window.boundary() - 1)?;
                ensure!(
                    output
                        .read_optional(format!("vote-{:020}.norito", self.window.boundary()), 8192)?
                        .is_none()
                );
                root.write_atomic("transitions.norito", &self.approved, PublishMode::CreateNew)?;
            }
            Deployment::relay(
                script.clone(),
                network,
                roots.iter(),
                self.window.boundary(),
                self.window.boundary(),
            )
            .await?;
        }
        if last >= self.window.first() {
            let rotated = roots[4..].iter().chain(&roots[..4]);
            Deployment::relay(
                script,
                network,
                rotated,
                first.max(self.window.first()),
                last,
            )
            .await?;
        }
        Ok(())
    }

    // Preserve the original policy and publish a separate pinned interval
    // only after independently replaying the handoff from signed genesis.
    pub(super) fn successor(&self, network: &Network) -> Result<Deployment> {
        let wire = network.genesis().0.encode_wire()?;
        let deployment = &self.deployment;
        let policy = deployment.policy.create_child("successor")?;
        let release =
            OwnerDirectory::open(network.env_dir())?.open_private_child("stock-release")?;
        let mut make = Command::new(&deployment.cli);
        make.args([
            "policy",
            "--pq-beacon",
            "--network-id",
            &network.network_id().to_string(),
            "--chain",
            network.chain_id().as_str(),
            "--genesis-authority",
            &stock_genesis::authority().public_key().to_string(),
            "--genesis-sha256",
            &hex::encode(Sha256::digest(&wire)),
            "--schema",
            &hex::encode(self.schema),
            "--first",
            &self.window.first().to_string(),
            "--last",
            &self.window.last().to_string(),
        ])
        .arg("--genesis")
        .arg(release.path().join("genesis.norito"))
        .arg("--output")
        .arg(policy.path())
        .arg("--handoff-export")
        .arg(self.root(3).path().join("export"));
        for root in &deployment.roots[..4] {
            make.arg("--execution")
                .arg(root.path().join("export/enrollment.norito"));
        }
        for root in &deployment.roots[4..] {
            let home = root
                .path()
                .parent()
                .ok_or_else(|| eyre!("missing successor home"))?;
            make.arg("--witness")
                .arg(home.join("stock-witness/export/enrollment.norito"));
        }
        launch(&mut make)?;
        let bytes = policy.read("policy.norito", StockFinalityPolicyV1::MAX_POLICY_BYTES)?;
        let reader = StockHistoryV1::new(&bytes, network.network_id(), None)?;
        ensure!(reader.witness_heights() == (self.window.first()..=self.window.last()));
        // The first four roots supply votes and witnesses. Retired operators
        // follow all decisions as observers, including their original archive.
        let roots = deployment.roots[4..]
            .iter()
            .chain(&deployment.roots[..4])
            .map(|root| PrivateDirectory::open(root.path()).map_err(eyre::Report::from))
            .collect::<Result<Vec<_>>>()?;
        Deployment {
            cli: deployment.cli.clone(),
            roots,
            policy,
            public: release.create_child("successor-public")?,
            network: deployment.network,
            replay_timeout: deployment.replay_timeout,
            interval: self.window.first()..=self.window.last(),
        }
        .with_test_mirror()
    }
}
