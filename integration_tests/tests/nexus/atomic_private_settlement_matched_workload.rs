//! Shared economic workload for the two release benchmark profiles.
//!
//! This is N primary payments plus one mandatory sponsor reimbursement across
//! N exact dataspace buckets, composed with the retained benchmark session owner.

use super::*;
use iroha::data_model::{
    isi::settlement::{
        AtomicSettlementMovement, AtomicSettlementMovements, SettleAtomic, SettlementDetails,
        SettlementReceipt,
    },
    query::{asset::FindAssetDefinitionById, settlement::FindSettlementReceiptById},
};

#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::JsonSerialize)]
pub(super) struct BenchmarkPaymentV1 {
    pub(super) source: AssetId,
    pub(super) recipient: AccountId,
    pub(super) amount: u64,
}

#[derive(
    Clone, Debug, PartialEq, Eq, norito::Encode, norito::JsonSerialize, norito::NoritoSchema,
)]
#[norito_schema(
    name = "integration_tests::nexus::atomic_private_settlement_localnet::MatchedBenchmarkWorkloadV1"
)]
pub(super) struct MatchedBenchmarkWorkloadV1 {
    version: u8,
    participants: u16,
    seed: u64,
    session_attempt_index: u64,
    warmup: bool,
    sponsor: AccountId,
    /// Route order, independent of the canonical movement order in SettleAtomic.
    pub(super) payments: Vec<BenchmarkPaymentV1>,
    /// A separate economic movement required by the private V1 protocol.
    reimbursement: BenchmarkPaymentV1,
}

fn material(
    participants: usize,
    seed: u64,
    session_attempt_index: u64,
    warmup: bool,
    ordinal: usize,
    role: &[u8],
) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(b"iroha:matched-benchmark-workload:v1\0");
    digest.update((participants as u64).to_le_bytes());
    digest.update(seed.to_le_bytes());
    digest.update(session_attempt_index.to_le_bytes());
    digest.update([u8::from(warmup)]);
    digest.update((ordinal as u64).to_le_bytes());
    digest.update(role);
    digest.finalize().into()
}

impl MatchedBenchmarkWorkloadV1 {
    pub(super) fn new(
        participants: usize,
        seed: u64,
        session_attempt_index: u64,
        warmup: bool,
    ) -> Result<Self> {
        // The release matrix is bounded by 16. In particular, N=255 plus the
        // required reimbursement cannot fit SettleAtomic's 255-movement bound.
        ensure!(
            [2, 3, 4, 8, 16].contains(&participants),
            "unsupported matched benchmark N"
        );
        let mut payments = Vec::with_capacity(participants);
        for ordinal in 0..participants {
            let key = |role: &[u8]| -> Result<KeyPair> {
                Ok(KeyPair::try_from_seed(
                    material(
                        participants,
                        seed,
                        session_attempt_index,
                        warmup,
                        ordinal,
                        role,
                    )
                    .to_vec(),
                    Algorithm::Ed25519,
                )?)
            };
            let domain = Self::domain(participants, seed, session_attempt_index, warmup, ordinal)?;
            let definition = AssetDefinitionId::derive_from_components(domain, "cbdc".parse()?);
            payments.push(BenchmarkPaymentV1 {
                source: AssetId::with_scope(
                    definition,
                    AccountId::new(key(b"payer")?.public_key().clone()),
                    AssetBalanceScope::Dataspace(DataSpaceId::new((ordinal + 1) as u64)),
                ),
                recipient: AccountId::new(key(b"recipient")?.public_key().clone()),
                amount: 42 + ordinal as u64,
            });
        }
        let reimbursement = BenchmarkPaymentV1 {
            source: payments[0].source.clone(),
            recipient: ALICE_ID.clone(),
            amount: 5,
        };
        let workload = Self {
            version: 1,
            participants: participants as u16,
            seed,
            session_attempt_index,
            warmup,
            sponsor: ALICE_ID.clone(),
            payments,
            reimbursement,
        };
        workload.validate()?;
        Ok(workload)
    }

    pub(super) fn from_request(request: &RealProcessBenchmarkRequestV1) -> Result<Self> {
        Self::new(
            request.participants,
            request.seed,
            request.session_attempt_index,
            request.payload.warmup,
        )
    }

    /// The public `universal` home of a matched definition. A Global root refuses general
    /// restricted homes. Balances stay in `Dataspace(ordinal + 1)`, on the participant's
    /// own route, but nothing confines such a definition to that data space, and its name
    /// is public. This does not qualify a restricted home.
    fn domain(
        participants: usize,
        seed: u64,
        session_attempt_index: u64,
        warmup: bool,
        ordinal: usize,
    ) -> Result<DomainId> {
        let identity = material(
            participants,
            seed,
            session_attempt_index,
            warmup,
            ordinal,
            b"asset-definition",
        );
        DomainId::try_new(
            format!("matched{}", hex::encode(&identity[..16])),
            "universal",
        )
        .map_err(Into::into)
    }

    pub(super) fn payer_key(&self, ordinal: usize) -> Result<KeyPair> {
        ensure!(ordinal < self.payments.len(), "unknown workload payer");
        Ok(KeyPair::try_from_seed(
            material(
                usize::from(self.participants),
                self.seed,
                self.session_attempt_index,
                self.warmup,
                ordinal,
                b"payer",
            )
            .to_vec(),
            Algorithm::Ed25519,
        )?)
    }

    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 1
                && [2, 3, 4, 8, 16].contains(&usize::from(self.participants))
                && self.payments.len() == usize::from(self.participants)
                && self.sponsor == *ALICE_ID,
            "invalid matched workload identity"
        );
        let mut accounts = BTreeSet::new();
        let mut definitions = BTreeSet::new();
        for (ordinal, payment) in self.payments.iter().enumerate() {
            let recipient_key = KeyPair::try_from_seed(
                material(
                    usize::from(self.participants),
                    self.seed,
                    self.session_attempt_index,
                    self.warmup,
                    ordinal,
                    b"recipient",
                )
                .to_vec(),
                Algorithm::Ed25519,
            )?;
            let definition = AssetDefinitionId::derive_from_components(
                Self::domain(
                    usize::from(self.participants),
                    self.seed,
                    self.session_attempt_index,
                    self.warmup,
                    ordinal,
                )?,
                "cbdc".parse()?,
            );
            ensure!(
                payment.source.account()
                    == &AccountId::new(self.payer_key(ordinal)?.public_key().clone())
                    && payment.recipient == AccountId::new(recipient_key.public_key().clone())
                    && payment.source.definition() == &definition
                    && payment.source.scope()
                        == &AssetBalanceScope::Dataspace(DataSpaceId::new((ordinal + 1) as u64))
                    && payment.amount == 42 + ordinal as u64
                    && payment.source.account() != &self.sponsor
                    && payment.recipient != self.sponsor
                    && accounts.insert(payment.source.account().clone())
                    && accounts.insert(payment.recipient.clone())
                    && definitions.insert(definition),
                "matched workload payment differs from deterministic identity"
            );
        }
        ensure!(
            self.reimbursement
                == (BenchmarkPaymentV1 {
                    source: self.payments[0].source.clone(),
                    recipient: self.sponsor.clone(),
                    amount: 5
                }),
            "mandatory reimbursement differs"
        );
        self.movements()?;
        Ok(())
    }

    pub(super) fn digest(&self) -> Result<String> {
        self.validate()?;
        let mut bytes = b"iroha:matched-benchmark-economic-vector:v1\0".to_vec();
        bytes.extend(norito::encode_canonical(self)?);
        Ok(sha256_hex(&bytes))
    }

    pub(super) fn movements(&self) -> Result<AtomicSettlementMovements> {
        let mut movements = self
            .payments
            .iter()
            .chain(std::iter::once(&self.reimbursement))
            .map(|payment| AtomicSettlementMovement {
                source: payment.source.clone(),
                recipient: payment.recipient.clone(),
                quantity: Quantity::from(payment.amount),
            })
            .collect::<Vec<_>>();
        movements.sort_by(|a, b| (&a.source, &a.recipient).cmp(&(&b.source, &b.recipient)));
        AtomicSettlementMovements::try_from(movements).map_err(|error| eyre!(error))
    }

    pub(super) fn settlement(
        &self,
        network_id: iroha::data_model::NetworkId,
        expiry: u64,
    ) -> Result<SettleAtomic> {
        Ok(SettleAtomic::new(
            network_id,
            iroha::data_model::isi::SettlementId::new(
                self.payments
                    .first()
                    .ok_or_else(|| eyre!("empty payment vector"))?
                    .source
                    .account()
                    .clone(),
                format!("matched_{}", self.digest()?).parse()?,
            ),
            self.movements()?,
            iroha_data_model::isi::AtomicSettlementEscrows::empty(),
            NonZeroU64::new(expiry).ok_or_else(|| eyre!("zero settlement expiry"))?,
            Metadata::default(),
        ))
    }

    pub(super) fn private_data(&self) -> Result<Vec<PrivateSettlementLegPrivateData>> {
        self.validate()?;
        let digest = self.digest()?;
        self.payments
            .iter()
            .enumerate()
            .map(|(ordinal, payment)| {
                Ok(PrivateSettlementLegPrivateData {
                    payer: self.payer_key(ordinal)?,
                    recipient: KeyPair::try_from_seed(
                        material(
                            usize::from(self.participants),
                            self.seed,
                            self.session_attempt_index,
                            self.warmup,
                            ordinal,
                            b"recipient",
                        )
                        .to_vec(),
                        Algorithm::Ed25519,
                    )?,
                    amount: u128::from(payment.amount),
                    memo: format!("matched:{digest}:{ordinal}").into_bytes(),
                })
            })
            .collect()
    }

    pub(super) fn governance(
        &self,
        routes: &[PrivateSettlementRouteV1],
        activation: u64,
        expiry: u64,
    ) -> Result<Vec<GovernedLeg>> {
        self.validate()?;
        ensure!(
            routes.len() == self.payments.len(),
            "matched governance route count differs"
        );
        for (ordinal, route) in routes.iter().enumerate() {
            ensure!(
                route.dataspace_id == DataSpaceId::new((ordinal + 1) as u64)
                    && route.lane_id == LaneId::new((ordinal + 1) as u32),
                "matched governance route differs"
            );
        }
        let definitions = self
            .payments
            .iter()
            .map(|p| p.source.definition().clone())
            .collect::<Vec<_>>();
        let mut governed =
            governed_legs_with_asset_definitions(routes, activation, expiry, Some(&definitions))?;
        // Pool and hidden asset-binding material is unique per economic attempt;
        // the existing signed governance and proof owners validate these values.
        for (ordinal, leg) in governed.iter_mut().enumerate() {
            leg.governance = PrivateSettlementPoolGovernanceV1::from_restricted_mapping(
                leg.route,
                PrivacyPoolIdV1::new(material(
                    usize::from(self.participants),
                    self.seed,
                    self.session_attempt_index,
                    self.warmup,
                    ordinal,
                    b"pool",
                )),
                definitions[ordinal].clone(),
                material(
                    usize::from(self.participants),
                    self.seed,
                    self.session_attempt_index,
                    self.warmup,
                    ordinal,
                    b"asset-binding",
                ),
                &leg.policy,
                leg.governance.body.lifecycle,
            )?;
        }
        Ok(governed)
    }

    /// Register both ends before funding. Account registration charges a bounded
    /// record read per account, so batching all attempts in genesis exceeds block gas.
    pub(super) fn register_accounts(
        &self,
        mut commit: impl FnMut(InstructionBox) -> Result<()>,
    ) -> Result<()> {
        self.validate()?;
        for (ordinal, payment) in self.payments.iter().enumerate() {
            for id in [payment.source.account(), &payment.recipient] {
                commit(Register::account(Account::new(id.clone())).into())
                    .wrap_err_with(|| format!("register matched account for leg {ordinal}"))?;
            }
        }
        Ok(())
    }

    /// Only the domains and their handoff to the sponsor require genesis.
    pub(super) fn genesis(&self) -> Result<Vec<InstructionBox>> {
        self.validate()?;
        // Keep per-attempt monetary instructions out of the bounded topology bootstrap.
        // Only genesis can register the domains. Each is handed to the sponsor
        // so it can issue the assets on their actual routes after activation.
        // The test network already grants Alice the complete ledger read permission.
        let mut universal = Vec::new();
        for ordinal in 0..self.payments.len() {
            let domain = Self::domain(
                usize::from(self.participants),
                self.seed,
                self.session_attempt_index,
                self.warmup,
                ordinal,
            )?;
            universal.push(Register::domain(Domain::new(domain.clone())).into());
            universal.push(
                Transfer::domain(
                    SAMPLE_GENESIS_ACCOUNT_ID.clone(),
                    domain,
                    self.sponsor.clone(),
                )
                .into(),
            );
        }
        Ok(universal)
    }
}

/// Each source signs at most one consent, including the source of the
/// reimbursement. Fund its full signed maximum from the sponsor's own XOR.
pub(super) fn payer_fee_transfer(payer: &AccountId) -> InstructionBox {
    Transfer::asset_quantity(
        AssetId::new(nexus_fee_asset_definition_id(), ALICE_ID.clone()),
        NEXUS_FEE_SIGNED_MAXIMUM,
        payer.clone(),
    )
    .into()
}

/// Every setup instruction uses its own signed, fee-bounded transaction.
pub(super) fn paid_setup(network: &Network) -> impl FnMut(InstructionBox) -> Result<()> {
    let sponsor = network.client();
    move |instruction| {
        let client = sponsor.account_client();
        let transaction = client
            .prepare_transaction(iroha::client::AccountTransactionDraft::new(
                [instruction],
                bounded_nexus_fee(),
                Metadata::default(),
            ))
            .and_then(|payload| client.sign_transaction(payload))
            .wrap_err("build matched setup transaction")?;
        sponsor.submit_transaction_and_wait(&transaction)?;
        Ok(())
    }
}

/// Both profiles pay for the same setup before any timed request.
pub(super) fn prepare_matched_assets(
    network: &Network,
    workloads: &[MatchedBenchmarkWorkloadV1],
) -> Result<()> {
    commit_matched_setup(workloads, paid_setup(network))?;
    let sponsor = network.client();
    let client = sponsor.client();
    check_matched_supply(
        workloads,
        |source| read_control_holding(client, source),
        |definition| {
            Ok(client
                .query_single(FindAssetDefinitionById::new(definition.clone()))?
                .total_quantity()
                .clone())
        },
    )
}

/// The value of one source: its payment, a spare amount and any reimbursement.
fn matched_mint(ordinal: usize, amount: u64) -> u64 {
    amount + 8 + if ordinal == 0 { 5 } else { 0 }
}

/// Each definition's whole supply is in its payer's own data space bucket. Its home does
/// not confine it, so no other account or data space may hold any of it before a run.
fn check_matched_supply(
    workloads: &[MatchedBenchmarkWorkloadV1],
    mut holding: impl FnMut(&AssetId) -> Result<Quantity>,
    mut supply: impl FnMut(&AssetDefinitionId) -> Result<Quantity>,
) -> Result<()> {
    for payment in workloads
        .iter()
        .flat_map(|workload| workload.payments.iter().enumerate())
    {
        let (ordinal, payment) = payment;
        let minted = Quantity::from(matched_mint(ordinal, payment.amount));
        ensure!(
            holding(&payment.source)? == minted && supply(payment.source.definition())? == minted,
            "matched leg {ordinal} is not held entirely in its own data space"
        );
    }
    Ok(())
}

/// Separate the global fee transfer from each routed definition and mint.
/// Wait for the definition to commit before the router resolves the mint.
fn commit_matched_setup(
    workloads: &[MatchedBenchmarkWorkloadV1],
    mut commit: impl FnMut(InstructionBox) -> Result<()>,
) -> Result<()> {
    ensure!(!workloads.is_empty(), "session workload set is empty");
    for workload in workloads {
        workload.register_accounts(&mut commit)?;
        for (ordinal, payment) in workload.payments.iter().enumerate() {
            let domain = MatchedBenchmarkWorkloadV1::domain(
                usize::from(workload.participants),
                workload.seed,
                workload.session_attempt_index,
                workload.warmup,
                ordinal,
            )?;
            let definition = AssetDefinition::numeric(
                payment.source.definition().clone(),
                format!("Matched CBDC {}", ordinal + 1),
                AssetBalancePolicy::DataspaceRestricted,
                Some(domain),
            );
            let instructions: [InstructionBox; 3] = [
                payer_fee_transfer(payment.source.account()),
                Register::asset_definition(definition).into(),
                Mint::asset_quantity(
                    matched_mint(ordinal, payment.amount),
                    payment.source.clone(),
                )
                .into(),
            ];
            for instruction in instructions {
                commit(instruction)
                    .wrap_err_with(|| format!("commit matched setup for leg {ordinal}"))?;
            }
        }
    }
    Ok(())
}

#[test]
fn matched_genesis_keeps_single_routes_and_bounds_each_signed_entry() -> Result<()> {
    // A registered session has five warmups and three measured attempts.
    const SESSION: u64 = 8;
    // The default `ivm_gas_limit_per_block`. Genesis is one block and has no exemption.
    const BLOCK_GAS: u64 = 4_000_000;
    let limit = FastpqSourcePolicyV1::BOOTSTRAP_NETWORK_INPUTS as usize;
    let mut generated = None;
    for (participants, count) in [
        (2, 1),
        (3, 1),
        (4, 1),
        (8, 1),
        (2, SESSION),
        (3, 6),
        (3, SESSION),
        (4, SESSION),
        (8, SESSION),
        (16, 1),
        (16, SESSION),
    ] {
        let shape = TopologyShape::new(participants);
        let entries = (0..shape.process_count())
            .map(|i| {
                let key = KeyPair::try_from_seed(
                    vec![u8::try_from(i + 1).unwrap(); 32],
                    Algorithm::BlsNormal,
                )
                .unwrap();
                let pop = iroha_crypto::bls_normal_pop_prove(key.private_key()).unwrap();
                GenesisTopologyEntry::new(PeerId::new(key.public_key().clone()), pop)
            })
            .collect::<Vec<_>>();
        let peers = entries.iter().map(|e| e.peer.clone()).collect::<Vec<_>>();
        let mut original = genesis_post_topology(
            shape,
            &peers,
            &entries[shape.global_validator_count()..],
            REAL_PROCESS_BENCHMARK_BLOCK_CADENCE,
        );
        let workloads = (0..count)
            .map(|i| MatchedBenchmarkWorkloadV1::new(participants, 7, i, false))
            .collect::<Result<Vec<_>>>()?;
        original.push(matched_session_genesis(shape, &workloads)?);
        let batches = pack_single_route_genesis(original.clone());
        assert!(batches.iter().flatten().eq(original.iter().flatten()));
        let instructions = original.iter().flatten().cloned().collect::<Vec<_>>();
        let gas =
            iroha_core::gas::meter_instructions(&instructions, &iroha_core::gas::DEFAULT_ZK_GAS)
                .map_err(|refusal| eyre!("meter matched genesis: {refusal:?}"))?;
        if (participants, count) == (8, SESSION) {
            // TODO: register the accounts of large sessions after genesis. Each account costs
            // about 43,000 gas, and this session has 128, so its network cannot start.
            assert!(gas > BLOCK_GAS, "N=8 sessions={count}: {gas}");
        } else if participants < 16 {
            assert!(
                gas < BLOCK_GAS,
                "N={participants} sessions={count}: {gas} gas"
            );
            // The builder adds the same generated entries for every topology.
            let network = matched_benchmark_builder(shape, &workloads, "bounded")?.build();
            let inputs = network.genesis().0.external_transactions().count();
            assert!(
                inputs <= limit,
                "N={participants} sessions={count}: {inputs}"
            );
            assert_eq!(
                *generated.get_or_insert(inputs - batches.len()),
                inputs - batches.len()
            );
        } else {
            // TODO: sixteen committees need more stake entries than bootstrap admits.
            assert!(batches.len() + generated.unwrap() > limit);
        }
        let intrinsic = FastpqSourcePolicyV1::bootstrap().intrinsic;
        let cap = intrinsic.max_deltas.min(intrinsic.max_transcripts) as usize;
        let mut total = 0;
        for batch in batches {
            let count = batch
                .iter()
                .filter(|i| {
                    i.as_any().is::<RegisterPublicLaneValidator>()
                        || i.as_any().is::<iroha::data_model::isi::MintBox>()
                })
                .count();
            assert!((1..=cap).contains(&count));
            total += count;
        }
        assert_eq!(total, 1 + 2 * shape.process_count());
    }
    Ok(())
}

#[test]
fn retained_n3_genesis_and_paid_setup_cover_warmups_and_measured_payers() -> Result<()> {
    let workloads = (0..8)
        .map(|index| MatchedBenchmarkWorkloadV1::new(3, 7, index, index < 5))
        .collect::<Result<Vec<_>>>()?;
    let network =
        matched_benchmark_builder(TopologyShape::new(3), &workloads, "retained-setup")?.build();
    assert!(
        network.genesis().0.external_transactions().count()
            <= FastpqSourcePolicyV1::BOOTSTRAP_NETWORK_INPUTS as usize
    );
    assert!(prepare_matched_assets(&network, &[]).is_err());
    let mut committed = Vec::new();
    commit_matched_setup(&workloads, |instruction| {
        committed.push(instruction);
        Ok(())
    })?;
    let mut payers = BTreeSet::new();
    let mut entries = committed.iter();
    for workload in &workloads {
        for payment in &workload.payments {
            for id in [payment.source.account(), &payment.recipient] {
                let registration: InstructionBox =
                    Register::account(Account::new(id.clone())).into();
                assert_eq!(entries.next(), Some(&registration));
            }
        }
        for (ordinal, payment) in workload.payments.iter().enumerate() {
            let payer = payment.source.account().clone();
            assert!(payers.insert(payer.clone()));
            let transfer: InstructionBox = Transfer::asset_quantity(
                AssetId::new(nexus_fee_asset_definition_id(), workload.sponsor.clone()),
                NEXUS_FEE_SIGNED_MAXIMUM,
                payer,
            )
            .into();
            assert_eq!(entries.next(), Some(&transfer));
            let definition = entries.next().expect("paid asset registration");
            assert!(matches!(
                definition
                    .as_any()
                    .downcast_ref::<iroha::data_model::isi::RegisterBox>(),
                Some(iroha::data_model::isi::RegisterBox::AssetDefinition(_))
            ));
            let mint: InstructionBox = Mint::asset_quantity(
                payment.amount + 8 + if ordinal == 0 { 5 } else { 0 },
                payment.source.clone(),
            )
            .into();
            assert_eq!(entries.next(), Some(&mint));
        }
    }
    assert!(entries.next().is_none());
    assert_eq!(payers.len(), 24);
    let funding = 2 * workloads[0].payments.len();
    for fail_at in [
        0,
        1,
        2,
        funding,
        funding + 1,
        funding + 2,
        committed.len() - 1,
    ] {
        let mut calls = 0;
        let result = commit_matched_setup(&workloads, |instruction| {
            assert_eq!(instruction, committed[calls]);
            calls += 1;
            ensure!(calls <= fail_at, "rejected paid setup");
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(calls, fail_at + 1);
    }
    Ok(())
}

#[test]
fn matched_builder_retains_signed_carrier_fee_policy() -> Result<()> {
    // A replacement genesis factory silently discards prior parameter instructions.
    let workloads = [MatchedBenchmarkWorkloadV1::new(3, 7, 0, false)?];
    let shape = TopologyShape {
        participants: 3,
        public_only: true,
    };
    let network = matched_benchmark_builder(shape, &workloads, "paid-control")?.build();
    let fees = iroha_genesis::signed_genesis_root_fee_policy(&network.genesis().0)?;
    assert_eq!(fees.fee_asset_id, nexus_fee_asset_definition_id());
    assert_eq!(
        fees.per_instruction_fee,
        NEXUS_FEE_PER_PRIVATE_SETTLEMENT_CARRIER.parse().unwrap()
    );
    assert_eq!(fees.base_fee, Quantity::zero());
    assert_eq!(fees.per_byte_fee, Quantity::zero());
    Ok(())
}

// Only the matched session reads the complete cross-route balance snapshot and
// receipt. Install the same read grants once for both benchmark profiles, outside
// the per-attempt funding transactions. The separate leakage fixture has none.
fn matched_session_genesis(
    shape: TopologyShape,
    workloads: &[MatchedBenchmarkWorkloadV1],
) -> Result<Vec<InstructionBox>> {
    use iroha_executor_data_model::permission::query::CanReadRestrictedDataspace;

    shape.validate()?;
    ensure!(!workloads.is_empty(), "session workload set is empty");
    let mut universal = Vec::new();
    for workload in workloads {
        ensure!(
            workload.payments.len() == shape.participants,
            "wrong matched data space count"
        );
        universal.extend(workload.genesis()?);
    }
    for ordinal in 0..shape.participants {
        if shape.participant_visibility(ordinal) == LaneVisibility::Restricted {
            let permission = CanReadRestrictedDataspace {
                dataspace: DataSpaceId::new(u64::try_from(ordinal + 1)?),
            };
            universal.push(Grant::account_permission(permission, ALICE_ID.clone()).into());
        }
    }
    Ok(universal)
}

pub(super) fn matched_benchmark_builder(
    shape: TopologyShape,
    workloads: &[MatchedBenchmarkWorkloadV1],
    network_seed: &str,
) -> Result<NetworkBuilder> {
    let universal = matched_session_genesis(shape, workloads)?;
    // Benchmark sessions measure latency on the protocol-default signed cadence.
    let cadence = REAL_PROCESS_BENCHMARK_BLOCK_CADENCE;
    Ok(
        localnet_builder_with_funding(shape, cadence, universal, Vec::new())
            .with_base_seed(network_seed.to_owned())
            .with_private_settlement_route_control(),
    )
}

pub(super) fn matched_workload_record(
    request: &RealProcessBenchmarkRequestV1,
    request_sha: &str,
    network_id: iroha::data_model::NetworkId,
) -> Result<HarnessJsonValue> {
    let workload = MatchedBenchmarkWorkloadV1::from_request(request)?;
    #[derive(norito::JsonSerialize)]
    struct Record<'a> {
        version: u8,
        protocol: &'static str,
        request_id: &'a str,
        invocation_nonce: &'a str,
        request_sha256: &'a str,
        configuration_sha256: &'a str,
        network_id: iroha::data_model::NetworkId,
        economic_vector_sha256: String,
        canonical_economic_vector_hex: String,
        workload_manifest_sha256: &'a str,
        workload: &'a MatchedBenchmarkWorkloadV1,
    }
    norito::json::to_value(&Record {
        version: 1,
        protocol: "AtomicPrivateSettlementV1",
        request_id: &request.request_id,
        invocation_nonce: &request.invocation_nonce,
        request_sha256: request_sha,
        configuration_sha256: &request.configuration_sha256,
        network_id,
        economic_vector_sha256: workload.digest()?,
        canonical_economic_vector_hex: hex::encode(norito::encode_canonical(&workload)?),
        workload_manifest_sha256: &request.workload_manifest_sha256,
        workload: &workload,
    })
    .map_err(Into::into)
}

#[cfg(unix)]
pub(super) fn publish_matched_workload(
    request: &RealProcessBenchmarkRequestV1,
    request_sha: &str,
    network: &Network,
    workload: &MatchedBenchmarkWorkloadV1,
    root: &Path,
) -> Result<()> {
    ensure!(
        *workload == MatchedBenchmarkWorkloadV1::from_request(request)?,
        "request/workload differs"
    );
    ensure!(
        root.canonicalize()? == root,
        "benchmark evidence root must be canonical"
    );
    write_smoke_evidence(
        root,
        "matched-workload.json",
        &matched_workload_record(request, request_sha, network.network_id())?,
    )?;
    Ok(())
}

pub(super) fn transparent_control_balance_expectations(
    workload: &MatchedBenchmarkWorkloadV1,
    initial: &[TransparentControlBalanceExpectation],
) -> Result<Vec<TransparentControlBalanceExpectation>> {
    workload.validate()?;
    control_balance_expectations(&workload.movements()?, initial)
}

pub(super) fn control_balance_expectations(
    movements: &AtomicSettlementMovements,
    initial: &[TransparentControlBalanceExpectation],
) -> Result<Vec<TransparentControlBalanceExpectation>> {
    movements.validate().map_err(|e| eyre!(e))?;
    let expected_ids = movements
        .as_slice()
        .iter()
        .flat_map(|m| [m.source.clone(), m.destination()])
        .collect::<BTreeSet<_>>();
    let mut balances = initial
        .iter()
        .map(|row| (row.asset_id.clone(), row.amount.clone()))
        .collect::<BTreeMap<_, _>>();
    ensure!(
        balances.len() == initial.len()
            && balances.keys().cloned().collect::<BTreeSet<_>>() == expected_ids,
        "prestate omits or duplicates an economic bucket"
    );
    ensure!(
        initial
            .windows(2)
            .all(|pair| pair[0].asset_id < pair[1].asset_id),
        "prestate economic buckets are not in canonical order"
    );
    for movement in movements.as_slice() {
        let source = balances
            .get_mut(&movement.source)
            .expect("complete source inventory");
        *source = source
            .checked_sub(&movement.quantity)
            .wrap_err("prestate source is underfunded")?;
        let destination = balances
            .get_mut(&movement.destination())
            .expect("complete destination inventory");
        *destination = destination
            .checked_add(&movement.quantity)
            .wrap_err("destination overflow")?;
    }
    Ok(balances
        .into_iter()
        .map(|(asset_id, amount)| TransparentControlBalanceExpectation { asset_id, amount })
        .collect())
}

/// Only the signed query's typed absence for this exact scoped holding can
/// denote zero. Its owner must already exist in the same committed state.
fn exact_control_balance(
    id: &AssetId,
    holding: Result<iroha::data_model::asset::Asset, iroha::query::QueryError>,
    registered_owner: impl FnOnce() -> Result<AccountId>,
) -> Result<Quantity> {
    use iroha::data_model::{
        ValidationFail,
        query::error::{FindError, QueryExecutionFail},
    };
    use iroha::query::QueryError;
    match holding {
        Ok(asset) => {
            ensure!(
                &asset.id == id,
                "transparent control returned a different balance bucket"
            );
            Ok(asset.value)
        }
        Err(QueryError::Validation(ValidationFail::QueryFailed(QueryExecutionFail::Find(
            FindError::Asset(missing),
        )))) if missing.as_ref() == id => {
            ensure!(
                &registered_owner()? == id.account(),
                "absent holding has a different owner"
            );
            Ok(Quantity::zero())
        }
        Err(error) => {
            Err(eyre::Report::new(error).wrap_err("read exact transparent control balance"))
        }
    }
}

fn stable_control_balances(
    ids: &[AssetId],
    mut height: impl FnMut() -> Result<u64>,
    mut read: impl FnMut(&AssetId) -> Result<Quantity>,
    mut publication: impl FnMut() -> Result<(u64, Hash)>,
) -> Result<Vec<TransparentControlBalanceExpectation>> {
    ensure!(
        !ids.is_empty() && ids.windows(2).all(|pair| pair[0] < pair[1]),
        "transparent control requires a nonempty canonical bucket inventory"
    );
    // The single-route latency control uses only global assets. The test
    // validator's commitment is defined for data space buckets exclusively.
    let scoped = ids
        .iter()
        .any(|id| id.scope() != &AssetBalanceScope::Global);
    let started = Instant::now();
    loop {
        let before = height()?;
        ensure!(before > 0, "transparent control has no committed genesis");
        let sample = ids
            .iter()
            .map(|id| {
                Ok(TransparentControlBalanceExpectation {
                    asset_id: id.clone(),
                    amount: read(id)?,
                })
            })
            .collect::<Result<Vec<_>>>()
            .and_then(|balances| {
                if scoped {
                    let (at, digest) = publication()?;
                    ensure!(
                        at == before && transparent_control_commitment(at, &balances)? == digest,
                        "signed holdings disagree with the validator's published balance vector"
                    );
                }
                Ok(balances)
            });
        let after = height()?;
        ensure!(after >= before, "transparent control tip regressed");
        if before == after {
            return sample;
        }
        // Discard the entire observation if a commit raced the point reads,
        // including any route disagreement observed while the tip advanced.
        ensure!(
            started.elapsed() < FINALITY_TIMEOUT,
            "transparent control tip did not stabilize"
        );
    }
}

/// The caller brackets all point reads with authenticated committed heights.
pub(super) fn read_control_holding(client: &SdkClient, id: &AssetId) -> Result<Quantity> {
    use iroha::data_model::query::account::prelude::FindAccountById;
    exact_control_balance(
        id,
        client.query_single(FindAssetById::new(id.clone())),
        || {
            Ok(client
                .query_single(FindAccountById::new(id.account().clone()))?
                .id)
        },
    )
}

pub(super) fn coherent_control_balances(
    client: &Client,
    ids: &[AssetId],
) -> Result<Vec<TransparentControlBalanceExpectation>> {
    // Torii supports singular signed reads across data spaces. The capability
    // manifest checks the genesis network and reports this peer's committed tip.
    let client = client
        .client()
        .with_request_deadline(Instant::now() + FINALITY_TIMEOUT);
    stable_control_balances(
        ids,
        || Ok(client.get_privacy_capabilities()?.committed_height),
        |id| read_control_holding(&client, id),
        || client.private_settlement_test_network_transparent_balance_commitment_v1(ids),
    )
}

pub(super) fn read_matched_control_prestate(
    network: &Network,
    shape: TopologyShape,
    workload: &MatchedBenchmarkWorkloadV1,
) -> Result<Vec<TransparentControlBalanceExpectation>> {
    workload.validate()?;
    read_control_prestate(network, shape, &workload.movements()?)
}

pub(super) fn read_control_prestate(
    network: &Network,
    shape: TopologyShape,
    movements: &AtomicSettlementMovements,
) -> Result<Vec<TransparentControlBalanceExpectation>> {
    let ids = movements
        .as_slice()
        .iter()
        .flat_map(|m| [m.source.clone(), m.destination()])
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let peers = network.all_peers().collect::<Vec<_>>();
    ensure!(
        peers.len() == shape.process_count(),
        "prestate omits a validator"
    );
    let first = coherent_control_balances(&peers[0].client(), &ids)?;
    for peer in &peers[1..] {
        ensure!(
            coherent_control_balances(&peer.client(), &ids)? == first,
            "validators disagree on authenticated exact prestate"
        );
    }
    control_balance_expectations(movements, &first)?;
    Ok(first)
}

pub(super) fn validate_matched_business_receipt(
    receipt: &SettlementReceipt,
    settlement: &SettleAtomic,
    carrier: &BlockHeader,
) -> Result<()> {
    let expected = settlement
        .movements
        .resolve()
        .map_err(|error| eyre!(error))?;
    ensure!(
        receipt.authority == *ALICE_ID
            && receipt.metadata == settlement.metadata
            && receipt.block_height == carrier.height().get()
            && receipt.block_hash == carrier.hash()
            && receipt.executed_at_ms == carrier.creation_time_ms,
        "business receipt authority/metadata/carrier differs"
    );
    ensure!(
        matches!(&receipt.details, SettlementDetails::Atomic(iroha_data_model::isi::AtomicSettlementDetails { movements, intent_hash, escrow_ids })
        if *movements == expected && *intent_hash == settlement.intent_hash()? && escrow_ids.is_empty()),
        "business receipt differs from complete signed matched intent"
    );
    Ok(())
}

pub(super) fn wait_for_matched_business_receipt(
    network: &Network,
    settlement: &SettleAtomic,
    carrier: &BlockHeader,
    started: Instant,
) -> Result<SettlementReceipt> {
    while started.elapsed() <= FINALITY_TIMEOUT {
        let mut observed = Vec::new();
        for peer in network.all_peers() {
            // network.client() is ALICE, the actual carrier sponsor and the
            // explicitly granted AllLedger reader; no payer-key query substitution.
            if let Ok(receipt) =
                peer.client()
                    .client()
                    .query_single(FindSettlementReceiptById::new(
                        settlement.settlement_id.clone(),
                    ))
            {
                validate_matched_business_receipt(&receipt, settlement, carrier)?;
                observed.push(receipt);
            }
        }
        if observed.len() == network.all_peers().count() {
            let first = observed.remove(0);
            ensure!(
                observed.iter().all(|receipt| receipt == &first),
                "validators disagree on immutable business receipt"
            );
            return Ok(first);
        }
        thread::sleep(POLL_INTERVAL);
    }
    // The existing canonical-carrier completion budget also bounds its joined
    // business receipt. No new deadline or retry classification is introduced.
    Err(benchmark_deadline_error(
        BenchmarkDeadlineStageV1::CanonicalCarrier,
        FINALITY_TIMEOUT,
        started.elapsed(),
    )
    .wrap_err("matched business receipt did not converge"))
}

pub(super) fn validate_matched_replay_details(
    details: &iroha_torii_shared::PipelineTransactionDetailsResponse,
    replay: &SignedTransaction,
    settlement: &SettleAtomic,
) -> Result<()> {
    use iroha::data_model::{
        ValidationFail, isi::error::InstructionExecutionError,
        transaction::error::TransactionRejectionReason,
    };
    let transaction = &details.transaction;
    let expected_entrypoint = replay.hash_as_entrypoint();
    ensure!(
        details.hash == expected_entrypoint.to_string()
            && transaction.entrypoint_hash() == &expected_entrypoint
            && transaction.entrypoint().hash() == expected_entrypoint
            && transaction.output_hash() == &iroha_crypto::HashOf::new(transaction.output()),
        "replay details substituted transaction or result binding"
    );
    let TransactionEntrypoint::External(retained) = transaction.entrypoint() else {
        return Err(eyre!("replay details are not an external transaction"));
    };
    ensure!(
        retained == replay && retained.hash() == replay.hash(),
        "replay details substituted signed transaction"
    );
    let expected = format!(
        "settlement id `{}` has already been committed",
        settlement.settlement_id
    );
    let result = transaction
        .result()
        .baseline()
        .ok_or_else(|| eyre!("native settlement replay did not produce its baseline result"))?;
    ensure!(
        matches!(&result.0,
        Err(TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
            InstructionExecutionError::InvariantViolation(message)))) if message.as_ref() == expected),
        "replay lacks the typed committed-settlement failure"
    );
    Ok(())
}

pub(super) fn wait_for_matched_replay_rejection(
    network: &Network,
    replay: &SignedTransaction,
    settlement: &SettleAtomic,
) -> Result<()> {
    use iroha::data_model::{ValidationFail, query::error::QueryExecutionFail};
    use iroha::query::QueryError;
    let started = Instant::now();
    while started.elapsed() <= FINALITY_TIMEOUT {
        let mut retained = Vec::new();
        for peer in network.all_peers() {
            let client = peer.client();
            let details = match client
                .client()
                .get_transaction_details(replay.hash_as_entrypoint())
            {
                Ok(details) => details,
                Err(QueryError::Validation(ValidationFail::QueryFailed(
                    QueryExecutionFail::NotFound | QueryExecutionFail::CapacityLimit,
                ))) => continue,
                Err(error) => {
                    return Err(eyre::Report::new(error)
                        .wrap_err("authenticated replay details query failed"));
                }
            };
            validate_matched_replay_details(&details, replay, settlement)?;
            let history = authenticated_native_history(network, &client)?;
            if !matched_replay_included(&history, &details.transaction)? {
                continue;
            }
            retained.push(norito::encode_canonical(&details.transaction)?);
        }
        if retained.len() == network.all_peers().count() {
            ensure!(
                retained.windows(2).all(|pair| pair[0] == pair[1]),
                "validators disagree on exact rejected replay record"
            );
            return Ok(());
        }
        thread::sleep(POLL_INTERVAL);
    }
    Err(benchmark_deadline_error(
        BenchmarkDeadlineStageV1::CanonicalCarrier,
        FINALITY_TIMEOUT,
        started.elapsed(),
    )
    .wrap_err("typed rejected replay did not converge on every canonical peer"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network_id() -> iroha::data_model::NetworkId {
        iroha::data_model::NetworkId::from_genesis_hash(
            HashOf::<BlockHeader>::from_untyped_unchecked(hash(0xE1)),
        )
    }

    fn prestate(
        workload: &MatchedBenchmarkWorkloadV1,
        source_amount: u64,
    ) -> Vec<TransparentControlBalanceExpectation> {
        let movements = workload.movements().unwrap();
        let sources = movements
            .as_slice()
            .iter()
            .map(|m| m.source.clone())
            .collect::<BTreeSet<_>>();
        movements
            .as_slice()
            .iter()
            .flat_map(|m| [m.source.clone(), m.destination()])
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|asset_id| {
                let amount = Quantity::from(if sources.contains(&asset_id) {
                    source_amount
                } else {
                    13_u64
                });
                TransparentControlBalanceExpectation { asset_id, amount }
            })
            .collect()
    }

    #[test]
    fn matched_session_grants_each_restricted_read_once_across_attempts() -> Result<()> {
        use iroha_executor_data_model::permission::query::CanReadRestrictedDataspace;

        iroha_test_network::init_instruction_registry();
        for n in [2, 3, 4, 8, 16] {
            let shape = TopologyShape::new(n);
            let workloads = [
                MatchedBenchmarkWorkloadV1::new(n, 8, 0, true)?,
                MatchedBenchmarkWorkloadV1::new(n, 8, 1, false)?,
            ];
            let session = matched_session_genesis(shape, &workloads)?;
            let grants = session
                .iter()
                .filter_map(|instruction| instruction.as_any().downcast_ref::<GrantBox>())
                .collect::<Vec<_>>();
            assert_eq!(grants.len(), n - 1);
            for (id, grant) in (2..=n).zip(grants) {
                let expected = Permission::from(CanReadRestrictedDataspace {
                    dataspace: DataSpaceId::new(u64::try_from(id)?),
                });
                assert!(matches!(
                    grant,
                    GrantBox::Permission(read) if read.destination == *ALICE_ID && read.object == expected
                ));
            }
            assert!(matched_session_genesis(shape, &[]).is_err());
            let other = TopologyShape::new(if n == 2 { 3 } else { 2 });
            assert!(matched_session_genesis(other, &workloads).is_err());
        }
        Ok(())
    }

    #[test]
    fn matched_workload_profiles_share_exact_vector_and_genesis() {
        iroha_test_network::init_instruction_registry();
        let mut private = benchmark_terminal_request_fixture();
        private.payload.profile = "private".to_owned();
        let a = MatchedBenchmarkWorkloadV1::from_request(&private).unwrap();
        let mut control = benchmark_terminal_request_fixture();
        control.payload.profile = "transparent_control".to_owned();
        control.request_id = "d".repeat(64);
        control.invocation_nonce = "e".repeat(64);
        let b = MatchedBenchmarkWorkloadV1::from_request(&control).unwrap();
        assert_eq!(a, b);
        let frame = norito::encode_canonical(&a).unwrap();
        assert_eq!(frame, norito::encode_canonical(&b).unwrap());
        let header = norito::core::Header::read(&mut frame.as_slice()).unwrap();
        assert_eq!(
            header.schema,
            norito::core::schema_hash_for_name(
                "integration_tests::nexus::atomic_private_settlement_localnet::MatchedBenchmarkWorkloadV1"
            )
        );
        assert_eq!(a.digest().unwrap(), b.digest().unwrap());
        let genesis = a.genesis().unwrap();
        assert_eq!(genesis.len(), 2 * a.payments.len());
        for pair in genesis.chunks_exact(2) {
            assert!(matches!(
                pair[0]
                    .as_any()
                    .downcast_ref::<iroha::data_model::isi::RegisterBox>(),
                Some(iroha::data_model::isi::RegisterBox::Domain(_))
            ));
            assert!(matches!(
                pair[1]
                    .as_any()
                    .downcast_ref::<iroha::data_model::isi::TransferBox>(),
                Some(iroha::data_model::isi::TransferBox::Domain(_))
            ));
        }
        assert!(
            genesis
                .iter()
                .all(|instruction| instruction.as_any().downcast_ref::<GrantBox>().is_none())
        );
        assert_eq!(
            norito::encode_canonical(&a.genesis().unwrap()).unwrap(),
            norito::encode_canonical(&b.genesis().unwrap()).unwrap()
        );
        assert_ne!(private.request_id, control.request_id);
    }

    #[test]
    fn matched_definitions_have_public_homes_and_one_data_space_bucket() -> Result<()> {
        for n in [2, 3, 4, 8, 16] {
            let workload = MatchedBenchmarkWorkloadV1::new(n, 8, 9, false)?;
            for ordinal in 0..n {
                let domain = MatchedBenchmarkWorkloadV1::domain(n, 8, 9, false, ordinal)?;
                assert_eq!(domain.dataspace(), &"universal".parse()?);
                let source = &workload.payments[ordinal].source;
                assert_eq!(
                    source.definition(),
                    &AssetDefinitionId::derive_from_components(domain, "cbdc".parse()?)
                );
                assert_eq!(
                    source.scope(),
                    &AssetBalanceScope::Dataspace(DataSpaceId::new(u64::try_from(ordinal + 1)?))
                );
            }
        }
        Ok(())
    }

    #[test]
    fn matched_supply_must_be_entirely_in_the_payer_bucket() -> Result<()> {
        let workloads = [
            MatchedBenchmarkWorkloadV1::new(3, 8, 0, true)?,
            MatchedBenchmarkWorkloadV1::new(3, 8, 1, false)?,
        ];
        let minted = workloads
            .iter()
            .flat_map(|w| w.payments.iter().enumerate())
            .map(|(i, p)| (p.source.clone(), Quantity::from(matched_mint(i, p.amount))))
            .collect::<BTreeMap<_, _>>();
        let supply = |definition: &AssetDefinitionId| -> Result<Quantity> {
            let (_, amount) = minted
                .iter()
                .find(|(source, _)| source.definition() == definition)
                .ok_or_else(|| eyre!("unknown definition"))?;
            Ok(amount.clone())
        };
        check_matched_supply(&workloads, |source| Ok(minted[source].clone()), supply)?;
        // One unit held elsewhere, or missing from the bucket, stops the setup.
        let one = Quantity::from(1_u64);
        let last = workloads[1].payments[2].source.clone();
        let elsewhere = |definition: &AssetDefinitionId| -> Result<Quantity> {
            let amount = supply(definition)?;
            Ok(if definition == last.definition() {
                amount.checked_add(&one)?
            } else {
                amount
            })
        };
        assert!(
            check_matched_supply(&workloads, |source| Ok(minted[source].clone()), elsewhere)
                .is_err()
        );
        let short = |source: &AssetId| -> Result<Quantity> {
            let amount = &minted[source];
            Ok(if source == &last {
                amount.checked_sub(&one)?
            } else {
                amount.clone()
            })
        };
        assert!(check_matched_supply(&workloads, short, supply).is_err());
        Ok(())
    }

    #[test]
    fn matched_workload_attempt_coordinates_are_disjoint_and_bounded() {
        let baseline = MatchedBenchmarkWorkloadV1::new(3, 8, 9, false).unwrap();
        for (n, seed, session_attempt_index, warmup) in [
            (2, 8, 9, false),
            (3, 7, 9, false),
            (3, 8, 10, false),
            (3, 8, 9, true),
        ] {
            let changed =
                MatchedBenchmarkWorkloadV1::new(n, seed, session_attempt_index, warmup).unwrap();
            assert_ne!(changed.digest().unwrap(), baseline.digest().unwrap());
            assert_ne!(changed.payments[0].source, baseline.payments[0].source);
        }
        for n in [0, 1, 5, 17, 254, 255, 256] {
            assert!(MatchedBenchmarkWorkloadV1::new(n, 8, 9, false).is_err());
        }
    }

    #[test]
    fn matched_workload_rejects_payment_scope_identity_and_reimbursement_substitution() {
        let baseline = MatchedBenchmarkWorkloadV1::new(3, 8, 9, false).unwrap();
        for field in 0..7 {
            let mut altered = baseline.clone();
            let last = altered.payments.last_mut().unwrap();
            match field {
                0 => last.amount += 1,
                1 => last.recipient = ALICE_ID.clone(),
                2 => {
                    last.source = AssetId::with_scope(
                        last.source.definition().clone(),
                        ALICE_ID.clone(),
                        *last.source.scope(),
                    )
                }
                3 => {
                    last.source = AssetId::new(
                        last.source.definition().clone(),
                        last.source.account().clone(),
                    )
                }
                4 => {
                    last.source = AssetId::with_scope(
                        cbdc_asset_definition_id(0),
                        last.source.account().clone(),
                        *last.source.scope(),
                    )
                }
                5 => altered.reimbursement.amount = 0,
                6 => altered.reimbursement.source = altered.payments[1].source.clone(),
                _ => unreachable!(),
            }
            assert!(altered.validate().is_err(), "accepted field {field}");
        }
    }

    #[test]
    fn matched_control_contains_all_primary_payments_and_mandatory_reimbursement() {
        for n in [2, 3, 4, 8, 16] {
            let workload = MatchedBenchmarkWorkloadV1::new(n, 8, 9, false).unwrap();
            let settlement = workload.settlement(network_id(), 1000).unwrap();
            let movements = settlement.movements.as_slice();
            assert_eq!(movements.len(), n + 1);
            assert_eq!(
                movements
                    .iter()
                    .map(|m| m.source.scope())
                    .collect::<BTreeSet<_>>()
                    .len(),
                n
            );
            let permissions = transparent_control_permissions(&settlement).unwrap();
            assert_eq!(permissions.len(), n);
            assert!(permissions.iter().all(|permission| permission.intent_hash
                == settlement.intent_hash().unwrap()
                && permission.settlement_id == settlement.settlement_id));
            assert!(
                movements
                    .iter()
                    .any(|m| m.source == workload.reimbursement.source
                        && m.recipient == *ALICE_ID
                        && m.quantity == Quantity::from(5_u64))
            );
            assert!(
                movements
                    .windows(2)
                    .all(|p| (&p[0].source, &p[0].recipient) < (&p[1].source, &p[1].recipient))
            );
        }
    }

    #[test]
    fn matched_balance_accepts_only_exact_registered_bucket_or_typed_absence() {
        use iroha::data_model::{
            ValidationFail,
            asset::Asset,
            query::error::{FindError, QueryExecutionFail},
        };
        use iroha::query::QueryError;
        let workload = MatchedBenchmarkWorkloadV1::new(3, 8, 9, false).unwrap();
        let id = &workload.payments[0].source;
        let other_scope = AssetId::new(id.definition().clone(), id.account().clone());
        let absent = |asset: &AssetId| {
            Err(QueryError::Validation(ValidationFail::QueryFailed(
                QueryExecutionFail::Find(FindError::Asset(Box::new(asset.clone()))),
            )))
        };
        let owner = || Ok(id.account().clone());
        assert_eq!(
            exact_control_balance(id, Ok(Asset::new(id.clone(), 7_u64)), || panic!("present"))
                .unwrap(),
            Quantity::from(7_u64)
        );
        assert_eq!(
            exact_control_balance(id, absent(id), owner).unwrap(),
            Quantity::zero()
        );
        assert!(exact_control_balance(id, absent(id), || Err(eyre!("unregistered"))).is_err());
        assert!(exact_control_balance(id, absent(id), || Ok(ALICE_ID.clone())).is_err());
        assert!(exact_control_balance(id, absent(&other_scope), owner).is_err());
        assert!(exact_control_balance(id, Ok(Asset::new(other_scope, 7_u64)), owner).is_err());
        for failure in [
            QueryExecutionFail::NotFound,
            QueryExecutionFail::CapacityLimit,
        ] {
            assert!(
                exact_control_balance(
                    id,
                    Err(QueryError::Validation(ValidationFail::QueryFailed(failure))),
                    owner
                )
                .is_err()
            );
        }
    }

    #[test]
    fn matched_balance_retries_whole_vector_on_tip_change_and_fails_closed() {
        let workload = MatchedBenchmarkWorkloadV1::new(3, 8, 9, false).unwrap();
        let ids = prestate(&workload, 1000)
            .into_iter()
            .map(|row| row.asset_id)
            .collect::<Vec<_>>();
        let expected = ids
            .iter()
            .map(|id| TransparentControlBalanceExpectation {
                asset_id: id.clone(),
                amount: Quantity::from(2_u64),
            })
            .collect::<Vec<_>>();
        let published = transparent_control_commitment(14, &expected).unwrap();
        let mut heights = [13, 14, 14, 14].into_iter();
        let mut reads = 0;
        let sample = stable_control_balances(
            &ids,
            || Ok(heights.next().unwrap()),
            |_| {
                reads += 1;
                Ok(Quantity::from(if reads <= ids.len() {
                    1_u64
                } else {
                    2_u64
                }))
            },
            || Ok((14, published)),
        )
        .unwrap();
        assert_eq!(reads, 2 * ids.len());
        assert_eq!(sample.len(), ids.len());
        assert!(
            sample
                .iter()
                .zip(&ids)
                .all(|(row, id)| &row.asset_id == id && row.amount == Quantity::from(2_u64))
        );
        let mut heights = [14, 13].into_iter();
        assert!(
            stable_control_balances(
                &ids,
                || Ok(heights.next().unwrap()),
                |_| Ok(Quantity::from(2_u64)),
                || Ok((14, published)),
            )
            .is_err()
        );
        assert!(
            stable_control_balances(
                &ids,
                || Ok(14),
                |_| Err(eyre!("read refused")),
                || panic!("failed read")
            )
            .is_err()
        );
        assert!(
            stable_control_balances(
                &[ids[0].clone(), ids[0].clone()],
                || Ok(14),
                |_| Ok(Quantity::zero()),
                || panic!("duplicate bucket")
            )
            .is_err()
        );
        for evidence in [
            Ok((15, transparent_control_commitment(15, &expected).unwrap())),
            Ok((
                14,
                transparent_control_commitment(14, &prestate(&workload, 1000)).unwrap(),
            )),
            Err(eyre!("publication refused")),
        ] {
            let mut evidence = Some(evidence);
            assert!(
                stable_control_balances(
                    &ids,
                    || Ok(14),
                    |_| Ok(Quantity::from(2_u64)),
                    || evidence.take().unwrap()
                )
                .is_err()
            );
        }
        let global = AssetId::new(ids[0].definition().clone(), ids[0].account().clone());
        let balances = stable_control_balances(
            &[global],
            || Ok(14),
            |_| Ok(Quantity::from(2_u64)),
            || panic!("global control"),
        )
        .unwrap();
        assert_eq!(balances[0].amount, Quantity::from(2_u64));
    }

    #[test]
    fn matched_balance_delta_uses_observed_prestate_not_genesis_constants() {
        let workload = MatchedBenchmarkWorkloadV1::new(3, 8, 9, false).unwrap();
        for amount in [500, 1234, 9000] {
            let initial = prestate(&workload, amount);
            let finalized = transparent_control_balance_expectations(&workload, &initial).unwrap();
            for payment in &workload.payments {
                let debit = payment.amount
                    + if payment.source == workload.reimbursement.source {
                        5
                    } else {
                        0
                    };
                assert_eq!(
                    finalized
                        .iter()
                        .find(|r| r.asset_id == payment.source)
                        .unwrap()
                        .amount,
                    Quantity::from(amount - debit)
                );
                let destination = AssetId::with_scope(
                    payment.source.definition().clone(),
                    payment.recipient.clone(),
                    *payment.source.scope(),
                );
                assert_eq!(
                    finalized
                        .iter()
                        .find(|r| r.asset_id == destination)
                        .unwrap()
                        .amount,
                    Quantity::from(13 + payment.amount)
                );
            }
        }
    }

    #[test]
    fn matched_balance_delta_rejects_incomplete_duplicate_or_underfunded_prestate() {
        let workload = MatchedBenchmarkWorkloadV1::new(3, 8, 9, false).unwrap();
        let mut omitted = prestate(&workload, 1000);
        omitted.pop();
        assert!(transparent_control_balance_expectations(&workload, &omitted).is_err());
        let mut duplicate = prestate(&workload, 1000);
        duplicate.push(duplicate[0].clone());
        assert!(transparent_control_balance_expectations(&workload, &duplicate).is_err());
        let mut reordered = prestate(&workload, 1000);
        reordered.swap(0, 1);
        assert!(transparent_control_balance_expectations(&workload, &reordered).is_err());
        assert!(
            transparent_control_balance_expectations(&workload, &prestate(&workload, 1)).is_err()
        );
    }

    #[test]
    fn matched_private_governance_and_funding_bind_the_same_payments() {
        let workload = MatchedBenchmarkWorkloadV1::new(3, 8, 9, false).unwrap();
        let routes = (0..3)
            .map(|ordinal| PrivateSettlementRouteV1 {
                dataspace_id: DataSpaceId::new(ordinal + 1),
                lane_id: LaneId::new((ordinal + 1) as u32),
                lane_incarnation: hash(0xE0 + ordinal as u8),
            })
            .collect::<Vec<_>>();
        let governed = workload.governance(&routes, 301, 1301).unwrap();
        let data = workload.private_data().unwrap();
        let manifest = proof_manifest(network_id(), 301, 1301, &governed).unwrap();
        assert_eq!(manifest.sponsor(), &*ALICE_ID);
        assert_eq!(manifest.public_fee_intent, bounded_nexus_fee());
        assert_eq!(manifest.reimbursement_leg_ordinal, 0);
        for ordinal in 0..3 {
            let payment = &workload.payments[ordinal];
            assert_eq!(
                &governed[ordinal].governance.body.asset_definition_id,
                payment.source.definition()
            );
            assert_eq!(
                &AccountId::new(data[ordinal].payer.public_key().clone()),
                payment.source.account()
            );
            assert_eq!(
                AccountId::new(data[ordinal].recipient.public_key().clone()),
                payment.recipient
            );
            assert_eq!(data[ordinal].amount, u128::from(payment.amount));
            let funding = private_settlement_funding(
                network_id(),
                &governed[ordinal].governance,
                ordinal,
                &data[ordinal],
            )
            .unwrap();
            assert_eq!(
                funding.opening.value,
                u128::from(payment.amount + 7 + if ordinal == 0 { 5 } else { 0 })
            );
            assert_ne!(funding.input_commitments[0], funding.input_commitments[1]);
        }
        let mut wrong = routes;
        wrong[2].dataspace_id = DataSpaceId::new(4);
        assert!(workload.governance(&wrong, 301, 1301).is_err());
    }

    #[test]
    fn matched_business_receipt_requires_complete_intent_and_canonical_carrier() {
        let workload = MatchedBenchmarkWorkloadV1::new(3, 8, 9, false).unwrap();
        let settlement = workload.settlement(network_id(), 1000).unwrap();
        let carrier = BlockHeader::new(NonZeroU64::new(500).unwrap(), None, None, 1234, 0);
        let receipt = SettlementReceipt {
            authority: ALICE_ID.clone(),
            metadata: Metadata::default(),
            block_height: 500,
            block_hash: carrier.hash(),
            executed_at_ms: 1234,
            details: SettlementDetails::Atomic(iroha_data_model::isi::AtomicSettlementDetails {
                movements: settlement.movements.resolve().unwrap(),
                intent_hash: settlement.intent_hash().unwrap(),
                escrow_ids: Vec::new(),
            }),
        };
        validate_matched_business_receipt(&receipt, &settlement, &carrier).unwrap();
        for field in 0..6 {
            let mut altered = receipt.clone();
            match field {
                0 => altered.authority = workload.payments[0].source.account().clone(),
                1 => altered.block_height += 1,
                2 => altered.block_hash = HashOf::from_untyped_unchecked(hash(0xF1)),
                3 => altered.executed_at_ms += 1,
                4 => {
                    if let SettlementDetails::Atomic(
                        iroha_data_model::isi::AtomicSettlementDetails { intent_hash, .. },
                    ) = &mut altered.details
                    {
                        *intent_hash = hash(0xF2);
                    }
                }
                5 => {
                    let mut movements = settlement.movements.resolve().unwrap().as_slice().to_vec();
                    movements.last_mut().unwrap().quantity = Quantity::one();
                    altered.details =
                        SettlementDetails::Atomic(iroha_data_model::isi::AtomicSettlementDetails {
                            movements: movements.try_into().unwrap(),
                            intent_hash: settlement.intent_hash().unwrap(),
                            escrow_ids: Vec::new(),
                        });
                }
                _ => unreachable!(),
            }
            assert!(validate_matched_business_receipt(&altered, &settlement, &carrier).is_err());
        }
    }

    #[test]
    fn matched_replay_requires_exact_authenticated_transaction_and_typed_result() {
        use iroha::data_model::{
            ValidationFail,
            block::execution_output::{
                ExecutionOutputC10V1, ExecutionOutputV1, ExecutionSourceC10V1,
            },
            isi::error::InstructionExecutionError,
            ivm_c10::{
                TransactionRejectionReasonC10V1, TransactionResultC10V1, ValidationFailC10V1,
            },
            query::CommittedTransaction,
            transaction::{
                TransactionBuilder, TransactionResult, error::TransactionRejectionReason,
            },
        };
        let settlement = MatchedBenchmarkWorkloadV1::new(3, 8, 9, false)
            .unwrap()
            .settlement(network_id(), 1000)
            .unwrap();
        let replay = TransactionBuilder::new(network_id(), ALICE_ID.clone(), bounded_nexus_fee())
            .with_instructions([InstructionBox::from(settlement.clone())])
            .sign(ALICE_KEYPAIR.private_key());
        let expected = format!(
            "settlement id `{}` has already been committed",
            settlement.settlement_id
        );
        let make = |reason: &str| {
            let result = TransactionResult::new(Err(TransactionRejectionReason::Validation(
                ValidationFail::InstructionFailed(InstructionExecutionError::InvariantViolation(
                    reason.to_owned().into(),
                )),
            )));
            let output = iroha::data_model::block::execution_output::ExecutionOutputV1::Network(
                iroha::data_model::block::execution_output::NetworkExecutionOutputV1 {
                    input_index: 0,
                    result,
                    completions: Vec::new(),
                },
            );
            iroha_torii_shared::PipelineTransactionDetailsResponse {
                hash: replay.hash_as_entrypoint().to_string(),
                transaction: CommittedTransaction {
                    block_hash: HashOf::from_untyped_unchecked(hash(77)),
                    entrypoint_hash: replay.hash_as_entrypoint(),
                    entrypoint_proof: iroha_crypto::MerkleProof::from_audit_path(0, Vec::new()),
                    entrypoint: TransactionEntrypoint::External(replay.clone()),
                    output_hash: iroha_crypto::HashOf::new(&output),
                    output_proof: iroha_crypto::MerkleProof::from_audit_path(0, Vec::new()),
                    output,
                },
            }
        };
        validate_matched_replay_details(&make(&expected), &replay, &settlement).unwrap();
        let mut wrong_family = make(&expected);
        wrong_family.transaction.output = ExecutionOutputV1::C10(ExecutionOutputC10V1 {
            source: ExecutionSourceC10V1::Network(0),
            result: TransactionResultC10V1(
                Err(TransactionRejectionReasonC10V1::Validation(
                    ValidationFailC10V1::InstructionFailed(
                        InstructionExecutionError::InvariantViolation(expected.clone().into()),
                    ),
                )),
                Vec::new(),
                None,
                Default::default(),
            ),
            completions: Vec::new(),
            trigger_lifecycle: None,
        });
        wrong_family.transaction.output_hash = HashOf::new(&wrong_family.transaction.output);
        assert!(validate_matched_replay_details(&wrong_family, &replay, &settlement).is_err());
        assert!(
            validate_matched_replay_details(&make("other invariant"), &replay, &settlement)
                .is_err()
        );
        let mut changed = make(&expected);
        changed.hash = hash(99).to_string();
        assert!(validate_matched_replay_details(&changed, &replay, &settlement).is_err());
        let mut changed = make(&expected);
        let iroha::data_model::block::execution_output::ExecutionOutputV1::Network(output) =
            &mut changed.transaction.output
        else {
            panic!("expected Network output");
        };
        output.result = TransactionResult::new(Ok(Default::default()));
        changed.transaction.output_hash = HashOf::new(&changed.transaction.output);
        assert!(validate_matched_replay_details(&changed, &replay, &settlement).is_err());
        let mut changed = make(&expected);
        changed.transaction.output_hash = HashOf::from_untyped_unchecked(hash(98));
        assert!(validate_matched_replay_details(&changed, &replay, &settlement).is_err());
    }
}
