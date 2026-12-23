//! Signed relay leases, manifest pinning and retirement on the four-validator network.

use super::{
    ALICE_ID, Account, AccountId, AssetId, Client, Domain, DomainId, FindDomainById, HasMetadata,
    InstructionBox, Json, KaigiId, KaigiRecord, LedgerClock, Level, Log, NetworkBuilder, NewKaigi,
    Register, Transfer, applied, bounded_client, identical_records, read_on_dedicated_thread,
    rejected_unchanged, sandbox, smart_contract_error,
};
use eyre::{Result, ensure, eyre};
use iroha_crypto::{Algorithm, KeyPair, hybrid::HybridKeyPair};
use iroha_data_model::{
    alias_setup::{AccountAliasRoleV1, AccountProvisionV1},
    isi::kaigi::{
        CreateKaigi, RegisterKaigiRelay, ReportKaigiRelayHealth, SetKaigiRelayManifest,
        UnregisterKaigiRelay,
    },
    kaigi::{
        KAIGI_RELAY_LEASE_MS_V1, KaigiRelayFeedback, KaigiRelayHealthStatus, KaigiRelayHop,
        KaigiRelayHpkeSuiteV1, KaigiRelayManifest, KaigiRelayRegistration,
        encode_kaigi_relay_hpke_key_v1, kaigi_relay_feedback_key, kaigi_relay_lease_key,
        kaigi_relay_metadata_key,
    },
};
use iroha_test_network::account_alias_setup_instruction;
use rand::SeedableRng;
use rand_chacha::ChaCha20Rng;

/// Three independent account keys, with a relay home separate from the call domain.
pub(super) struct Operators {
    home: DomainId,
    keys: Vec<KeyPair>,
}

/// Register the domain and universal accounts in authenticated genesis. Operators
/// acquire their primary aliases themselves after funding, before registration.
pub(super) fn provision(
    builder: NetworkBuilder,
    domain: &DomainId,
) -> Result<(NetworkBuilder, Operators)> {
    let home = DomainId::try_new("kaigirelay", domain.dataspace())?;
    let mut builder = builder.with_genesis_instruction(Register::domain(Domain::new(home.clone())));
    let mut keys = Vec::new();
    for seed in [0xd6, 0xd7, 0xd8] {
        let key = KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)?;
        let id = AccountId::new(key.public_key().clone());
        builder = builder.with_genesis_instruction(Register::account(Account::new(id)));
        keys.push(key);
    }
    Ok((builder, Operators { home, keys }))
}

/// Generate a fresh ML-KEM-768 relay key. The hybrid generator hedges the
/// supplied seed with OS entropy, so reuse the descriptor for the same lease.
pub(super) fn hpke_key(seed: u8) -> Result<Vec<u8>> {
    let pair = HybridKeyPair::try_generate(&mut ChaCha20Rng::from_seed([seed; 32]))?;
    Ok(encode_kaigi_relay_hpke_key_v1(
        KaigiRelayHpkeSuiteV1::MlKem768AuthPsk,
        pair.public().kyber_bytes(),
    )?)
}

fn hop(registration: &KaigiRelayRegistration) -> KaigiRelayHop {
    KaigiRelayHop {
        relay_id: registration.relay_id.clone(),
        hpke_public_key: registration.hpke_public_key.clone(),
        weight: 1,
    }
}

struct Operator {
    signer: Client,
    registration: KaigiRelayRegistration,
    lease: Option<u64>,
}

/// Expected retained rows, including the historical manifest after expiry.
pub(super) struct Route {
    home: DomainId,
    operators: Vec<Operator>,
    record: KaigiRecord,
    rotation: KaigiRelayRegistration,
    feedback: Option<KaigiRelayFeedback>,
}

impl Operators {
    /// Install three independently signed registrations and prove the lease boundary.
    pub(super) async fn exercise(
        self,
        network: &sandbox::SerializedNetwork,
        clock: &LedgerClock,
        clients: &[Client],
        domain: &DomainId,
        expired_relay: &KaigiRelayRegistration,
    ) -> Result<Route> {
        let host = &clients[0];
        let fee_source = AssetId::new(
            iroha_config::parameters::defaults::nexus::fees::fee_asset_id().parse()?,
            ALICE_ID.clone(),
        );
        let transfers = self.keys.iter().map(|key| {
            let id = AccountId::new(key.public_key().clone());
            Transfer::asset_quantity(fee_source.clone(), 100_000_u32, id).into()
        });
        applied(clients, host, "fund-relay-operators", transfers.collect()).await?;

        let mut operators = Vec::new();
        for (index, key) in self.keys.into_iter().enumerate() {
            let id = AccountId::new(key.public_key().clone());
            let signer =
                bounded_client(network.peers()[index].client_for(&id, key.private_key().clone()));
            let registration = KaigiRelayRegistration {
                relay_id: id.clone(),
                hpke_public_key: hpke_key(u8::try_from(index)?)?,
                bandwidth_class: 5,
            };
            applied(
                clients,
                &signer,
                &format!("register-relay-{index}"),
                vec![
                    account_alias_setup_instruction(
                        &format!("relay{index}@{}", self.home),
                        &id,
                        AccountProvisionV1::Existing,
                        AccountAliasRoleV1::Primary,
                    )?,
                    RegisterKaigiRelay {
                        relay: registration.clone(),
                    }
                    .into(),
                ],
            )
            .await?;
            // No idle blocks. The last committed header is the registration's clock.
            let lease = clock.now().await? + KAIGI_RELAY_LEASE_MS_V1;
            operators.push(Operator {
                signer,
                registration,
                lease: Some(lease),
            });
        }
        let manifest = KaigiRelayManifest {
            hops: operators.iter().map(|op| hop(&op.registration)).collect(),
            expiry_ms: operators
                .iter()
                .filter_map(|op| op.lease)
                .min()
                .ok_or_else(|| eyre!("missing relay leases"))?,
        };
        let mut call = NewKaigi::with_defaults(
            KaigiId::new(domain.clone(), "relay_lifecycle".parse()?),
            ALICE_ID.clone(),
        );
        call.relay_manifest = Some(manifest.clone());
        applied(
            clients,
            host,
            "relay-exact-lease-deadline",
            vec![
                CreateKaigi {
                    call: call.clone(),
                    commitment: None,
                    nullifier: None,
                    roster_root: None,
                    proof: None,
                }
                .into(),
            ],
        )
        .await?;
        let record = KaigiRecord::from_new(&call, clock.now().await?);
        let rotation = KaigiRelayRegistration {
            hpke_public_key: hpke_key(3)?,
            ..operators[1].registration.clone()
        };
        let mut route = Route {
            home: self.home,
            operators,
            record,
            rotation,
            feedback: None,
        };
        route.verify(clients).await?;
        route
            .check_live_guards(clock, clients, &manifest, expired_relay)
            .await?;
        // A pinned operator may renew the same descriptor. Its new deadline
        // must not silently extend the host's already signed route.
        let first = &mut route.operators[0];
        applied(
            clients,
            &first.signer,
            "relay-renew-live-lease",
            vec![
                RegisterKaigiRelay {
                    relay: first.registration.clone(),
                }
                .into(),
            ],
        )
        .await?;
        let renewed = clock.now().await? + KAIGI_RELAY_LEASE_MS_V1;
        ensure!(
            first.lease.is_some_and(|old| old < renewed),
            "operator renewal did not advance the lease"
        );
        first.lease = Some(renewed);
        route.verify(clients).await?;
        route.shorten_and_report(clock, clients, manifest).await?;
        Ok(route)
    }
}

impl Route {
    fn replace(&self, manifest: KaigiRelayManifest) -> InstructionBox {
        SetKaigiRelayManifest {
            call_id: self.record.id.clone(),
            relay_manifest: Some(manifest),
        }
        .into()
    }

    fn rotate(&self) -> InstructionBox {
        RegisterKaigiRelay {
            relay: self.rotation.clone(),
        }
        .into()
    }

    fn unregister(&self) -> InstructionBox {
        UnregisterKaigiRelay {
            relay_id: self.operators[0].registration.relay_id.clone(),
        }
        .into()
    }

    fn report(&self) -> ReportKaigiRelayHealth {
        ReportKaigiRelayHealth {
            call_id: self.record.id.clone(),
            relay_id: self.operators[0].registration.relay_id.clone(),
            status: KaigiRelayHealthStatus::Degraded,
            reported_at_ms: self.record.created_at_ms,
            notes: None,
        }
    }

    async fn check_live_guards(
        &self,
        clock: &LedgerClock,
        clients: &[Client],
        manifest: &KaigiRelayManifest,
        expired_relay: &KaigiRelayRegistration,
    ) -> Result<()> {
        let host = &clients[0];
        let mut beyond = manifest.clone();
        beyond.expiry_ms += 1;
        let pin = |op: &str, index: usize| {
            format!(
                "cannot {op} relay {}: active Kaigi {} manifest still references its registered HPKE key",
                self.operators[index].registration.relay_id, self.record.id
            )
        };
        for (label, signer, instruction, reason) in [
            (
                "relay-spoof",
                host,
                self.rotate(),
                "only the relay account may register or update itself".to_owned(),
            ),
            (
                "relay-overrun",
                host,
                self.replace(beyond),
                "relay manifest exceeds the operator's lease".to_owned(),
            ),
            (
                "relay-pinned-rotation",
                &self.operators[1].signer,
                self.rotate(),
                pin("rotate the HPKE key for", 1),
            ),
            (
                "relay-pinned-removal",
                &self.operators[0].signer,
                self.unregister(),
                pin("unregister", 0),
            ),
        ] {
            rejected_unchanged(
                clients,
                host,
                signer,
                &self.record.id,
                label,
                instruction,
                smart_contract_error(&reason),
                Some(&self.record),
            )
            .await?;
        }
        // A short future deadline and matching descriptor isolate the expired
        // genesis operator's lease from stale manifests and incorrect HPKE keys.
        let mut expired = manifest.clone();
        expired.hops[2] = hop(expired_relay);
        expired.expiry_ms = clock.now().await? + 60_000;
        ensure!(
            expired.expiry_ms < manifest.expiry_ms,
            "fresh relay lease exhausted"
        );
        rejected_unchanged(
            clients,
            host,
            host,
            &self.record.id,
            "relay-expired-operator",
            self.replace(expired),
            smart_contract_error("relay manifest exceeds the operator's lease"),
            Some(&self.record),
        )
        .await?;
        self.verify(clients).await
    }

    async fn shorten_and_report(
        &mut self,
        clock: &LedgerClock,
        clients: &[Client],
        mut manifest: KaigiRelayManifest,
    ) -> Result<()> {
        let host = &clients[0];
        manifest.expiry_ms = clock.now().await? + 30_000;
        let report = self.report();
        applied(
            clients,
            host,
            "relay-short-manifest-and-health",
            vec![self.replace(manifest.clone()), report.clone().into()],
        )
        .await?;
        self.record.set_relay_manifest(Some(manifest));
        self.feedback = Some(KaigiRelayFeedback {
            relay_id: report.relay_id,
            call: report.call_id,
            reported_by: ALICE_ID.clone(),
            status: report.status,
            reported_at_ms: report.reported_at_ms,
            notes: report.notes,
        });
        self.verify(clients).await
    }

    /// Expiry should release both pins while the call itself remains active.
    pub(super) async fn retire(&mut self, clock: &LedgerClock, clients: &[Client]) -> Result<()> {
        let host = &clients[0];
        let deadline = self
            .record
            .relay_manifest
            .as_ref()
            .ok_or_else(|| eyre!("missing short relay manifest"))?
            .expiry_ms;
        let now = clock.now().await?;
        if now < deadline {
            // Usually the intervening private workload has already crossed the
            // deadline. An idle chain needs a signed barrier to observe expiry.
            tokio::time::sleep(std::time::Duration::from_millis(deadline - now)).await;
            applied(
                clients,
                host,
                "relay-expiry-barrier",
                vec![Log::new(Level::INFO, "Kaigi relay expiry barrier".to_owned()).into()],
            )
            .await?;
            ensure!(
                clock.now().await? >= deadline,
                "relay deadline not committed"
            );
        }
        applied(
            clients,
            &self.operators[0].signer,
            "relay-retire",
            vec![self.unregister()],
        )
        .await?;
        self.operators[0].lease = None;
        self.feedback = None;
        applied(
            clients,
            &self.operators[1].signer,
            "relay-rotate",
            vec![self.rotate()],
        )
        .await?;
        self.operators[1].registration = self.rotation.clone();
        self.operators[1].lease = Some(clock.now().await? + KAIGI_RELAY_LEASE_MS_V1);
        rejected_unchanged(
            clients,
            host,
            host,
            &self.record.id,
            "relay-retired-feedback",
            self.report().into(),
            smart_contract_error(
                "relay manifest expiry must be greater than the current block time",
            ),
            Some(&self.record),
        )
        .await?;
        self.verify(clients).await
    }

    /// Compare each peer's signed domain query with expected descriptor, lease
    /// and feedback rows, including absence of the retired operator's rows.
    async fn verify(&self, clients: &[Client]) -> Result<()> {
        identical_records(clients, &self.record.id, Some(&self.record)).await?;
        let mut expected = Vec::new();
        for op in &self.operators {
            let id = &op.registration.relay_id;
            let feedback = self.feedback.as_ref().filter(|row| &row.relay_id == id);
            expected.push((
                kaigi_relay_metadata_key(id)?,
                op.lease
                    .map(|_| Json::try_new(&op.registration))
                    .transpose()?,
            ));
            expected.push((
                kaigi_relay_lease_key(id)?,
                op.lease.map(Json::try_new).transpose()?,
            ));
            expected.push((
                kaigi_relay_feedback_key(id)?,
                feedback.map(Json::try_new).transpose()?,
            ));
        }
        for (index, client) in clients.iter().enumerate() {
            let client = client.clone();
            let home = self.home.clone();
            let domain = read_on_dedicated_thread(move || {
                Ok(client.client().query_single(FindDomainById::new(home))?)
            })
            .await?;
            for (key, value) in &expected {
                ensure!(
                    domain.metadata().get(key) == value.as_ref(),
                    "unexpected relay row {key} on peer {index}"
                );
            }
        }
        Ok(())
    }

    /// Recheck historical call state and all relay rows on the persisted network.
    pub(super) async fn verify_after_restart(&self, clients: &[Client]) -> Result<()> {
        self.verify(clients).await
    }
}
