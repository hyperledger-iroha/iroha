//! Separate execution and Stock witness custody per process. The test owns
//! transport and public approvals. It never opens a validator's signing key.
use super::super::*;
use super::{BOUNDARY, FIRST, LAST};
use std::collections::BTreeMap;

const SCHEMA: [u8; 32] = [0x51; 32];

pub(super) struct Homes {
    deployment: Deployment,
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

    pub(super) fn commission(network: &Network) -> Result<Self> {
        ensure!(network.validators().len() == 4 && network.committee_validators().len() == 4);
        let mut deployment = Deployment::commission(network, SCHEMA, 2, Schedule::PqNpos)?;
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
        let approved = norito::encode_canonical(&BTreeMap::from([(BOUNDARY, seats)]))?;
        // Three incumbent voters start without a successor assignment. One
        // incumbent and all incoming observers start with the conditional plan.
        for root in &deployment.roots[3..] {
            root.write_atomic("transitions.norito", &approved, PublishMode::CreateNew)?;
        }
        deployment.policy = deployment.policy.create_child("successor")?;
        Ok(Self {
            deployment,
            initial: original.initial_keys,
            successor,
            approved,
        })
    }

    pub(super) async fn replicate(&self, first: u64, last: u64) -> Result<()> {
        ensure!(2 <= first && first <= last && last <= LAST);
        let roots = &self.deployment.roots;
        let script = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/native_game_sessions/stock/operator/votes.py");
        let network = self.deployment.network;
        if first < BOUNDARY {
            Deployment::relay(
                script.clone(),
                network,
                roots.iter(),
                first,
                last.min(BOUNDARY - 1),
            )
            .await?;
        }
        if (first..=last).contains(&BOUNDARY) {
            // Only install the local approval after the original freeze and
            // opening are archived. No key plan can arrive over the relay.
            for root in &roots[..3] {
                let output = root.open_child("export")?.open_child("archive")?;
                PqArchivedDecisionV1::read(output.path(), BOUNDARY - 1)?;
                ensure!(
                    output
                        .read_optional(format!("vote-{BOUNDARY:020}.norito"), 8192)?
                        .is_none()
                );
                root.write_atomic("transitions.norito", &self.approved, PublishMode::CreateNew)?;
            }
            Deployment::relay(script.clone(), network, roots.iter(), BOUNDARY, BOUNDARY).await?;
        }
        if last >= FIRST {
            let rotated = roots[4..].iter().chain(&roots[..4]);
            Deployment::relay(script, network, rotated, first.max(FIRST), last).await?;
        }
        Ok(())
    }

    // This gate exercises the witness assignment and full lineage, without
    // claiming a keyed State row or making a Stock payment on this network.
    pub(super) fn verify_handoff(&self, network: &Network) -> Result<()> {
        let wire = network.genesis().0.encode_wire()?;
        let deployment = &self.deployment;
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
            &hex::encode(SCHEMA),
            "--first",
            &FIRST.to_string(),
            "--last",
            &LAST.to_string(),
        ])
        .arg("--genesis")
        .arg(release.path().join("genesis.norito"))
        .arg("--output")
        .arg(deployment.policy.path())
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
        let bytes = deployment
            .policy
            .read("policy.norito", StockFinalityPolicyV1::MAX_POLICY_BYTES)?;
        let reader = StockHistoryV1::new(&bytes, network.network_id(), None)?;
        ensure!(reader.witness_heights() == (FIRST..=LAST));
        Ok(())
    }

    pub(super) fn verify_successor(self) -> Result<()> {
        // Verify all eight archives and replay the fresh policy from H1
        // against the incoming operator that was restarted at the boundary.
        let published = self.deployment.with_test_mirror()?;
        published.verify(LAST, 7)?;
        println!(
            "\nSTOCK_ROTATION_NETWORK={}",
            hex::encode(published.network.as_bytes())
        );
        Ok(())
    }
}
