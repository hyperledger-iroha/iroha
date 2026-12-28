//! Real independent root construction and explicit software custody for the native AMX service.

use super::*;
use iroha_config::base::toml::WriteExt as _;
use iroha_data_model::{
    account::{AccountController, NewAccount},
    block::consensus::SumeragiGenesisContextParameters,
    isi::{Grant, Mint, Register},
    parameter::Parameter,
    sns::{DATASPACE_ALIAS_SUFFIX_ID, NameSelectorV1},
    sumeragi_finality::authenticated_genesis,
};
use iroha_genesis::GenesisBuilder;
use iroha_test_network::PeerLifecycleEvent;
use std::{borrow::Cow, io::Write as _, path::Path, sync::LazyLock};
use toml::{Table, Value};

pub const CADENCE_MS: u64 = 1_000;
pub const PRINCIPAL: u32 = 1_000;
// Match the private-root authoring owner: the canonical SNS dataspace selector
// supplies the stable catalog manifest_hash, independently of signed child genesis.
// This is not an inline lane-governance or public Space Directory manifest digest.
const BANK_ALIASES: [&str; 2] = ["bank-a", "bank-b"];
static DATASPACE_MANIFEST_HASHES: LazyLock<[[u8; 32]; 2]> = LazyLock::new(|| {
    BANK_ALIASES.map(|alias| {
        let selector = NameSelectorV1::new(DATASPACE_ALIAS_SUFFIX_ID, alias)
            .expect("canonical private-root dataspace selector");
        assert_eq!(selector.normalized_label(), alias);
        selector.name_hash()
    })
});
pub static DATASPACES: LazyLock<[DataSpaceId; 2]> =
    LazyLock::new(|| DATASPACE_MANIFEST_HASHES.map(|hash| DataSpaceId::from_hash(&hash)));

fn private_root_catalog(bank: usize) -> Table {
    let alias = BANK_ALIASES[bank];
    Table::new()
        .write(
            "lane_catalog",
            vec![Value::Table(
                Table::new()
                    .write("index", 0_i64)
                    .write("alias", "private-root")
                    .write("dataspace", alias)
                    .write("visibility", "restricted")
                    .write("storage", "full_replica"),
            )],
        )
        .write(
            "dataspace_catalog",
            vec![Value::Table(
                Table::new()
                    .write("alias", alias)
                    .write(
                        "manifest_hash",
                        hex::encode(DATASPACE_MANIFEST_HASHES[bank]),
                    )
                    .write("fault_tolerance", 1_i64),
            )],
        )
        .write(["routing_policy", "default_lane"], 0_i64)
        .write(["routing_policy", "default_dataspace"], alias)
}

#[test]
fn private_root_catalog_uses_one_manifest_derived_identity_everywhere() {
    use iroha_config::base::{read::ConfigReader, toml::TomlSource, util::Emitter};
    use iroha_config::parameters::user::Nexus;

    assert!(DATASPACES[0] < DATASPACES[1]);
    for bank in 0..2 {
        assert_ne!(DATASPACES[bank], DataSpaceId::UNIVERSAL);
        let selector = NameSelectorV1::new(DATASPACE_ALIAS_SUFFIX_ID, BANK_ALIASES[bank])
            .expect("same private-root authoring selector");
        assert_eq!(selector.normalized_label(), BANK_ALIASES[bank]);
        assert_eq!(selector.name_hash(), DATASPACE_MANIFEST_HASHES[bank]);
        let table = private_root_catalog(bank);
        let encoded = toml::to_string(&table).unwrap();
        let user = ConfigReader::new()
            .without_env()
            .with_toml_source(TomlSource::inline(encoded.parse::<Table>().unwrap()))
            .read_and_complete::<Nexus>()
            .expect("exact authored private catalog must decode");
        let mut errors = Emitter::new();
        let actual = user.clone().parse(&mut errors);
        errors
            .into_result()
            .expect("manifest-derived catalog must validate");
        let actual = actual.expect("validated private catalog");
        assert_eq!(actual.dataspace_catalog.entries().len(), 1);
        assert_eq!(actual.dataspace_catalog.entries()[0].id, DATASPACES[bank]);
        assert_eq!(
            actual.lane_catalog.lanes()[0].dataspace_id,
            DATASPACES[bank]
        );
        assert_eq!(actual.routing_policy.default_dataspace, DATASPACES[bank]);
        assert!(
            user.dataspace_catalog[0].id.is_none(),
            "no numeric identity alias"
        );
        assert_eq!(
            DataSpaceId::from_hash(&DATASPACE_MANIFEST_HASHES[bank]),
            DATASPACES[bank],
        );
        let mut missing_manifest = user;
        missing_manifest.dataspace_catalog[0].manifest_hash = None;
        let mut errors = Emitter::new();
        assert!(missing_manifest.parse(&mut errors).is_none());
        assert!(
            format!("{:?}", errors.into_result().unwrap_err())
                .contains("must specify `manifest_hash`")
        );
    }
}

#[test]
fn private_root_catalog_is_restricted_full_replica_in_exact_signed_dataspace() {
    use iroha_config::base::{read::ConfigReader, toml::TomlSource, util::Emitter};
    use iroha_config::parameters::{actual, user};
    use iroha_data_model::nexus::{LaneStorageProfile, LaneVisibility};
    use iroha_model_base::topology::LaneId;

    let parse = |table: Table| -> actual::Nexus {
        let user = ConfigReader::new()
            .without_env()
            .with_toml_source(TomlSource::inline(table))
            .read_and_complete::<user::Nexus>()
            .expect("actual authored private catalog must decode");
        let mut errors = Emitter::new();
        let actual = user.parse(&mut errors);
        errors.into_result().expect("authored catalog must parse");
        actual.expect("parsed catalog")
    };
    for bank in 0..2 {
        let actual = parse(private_root_catalog(bank));
        actual
            .validate_private_root_geometry(DATASPACES[bank])
            .expect("each bank must satisfy the real private-root startup owner");
        let [lane] = actual.lane_catalog.lanes() else {
            panic!("one private physical lane")
        };
        assert_eq!(lane.id, LaneId::SINGLE);
        assert_eq!(lane.dataspace_id, DATASPACES[bank]);
        assert_eq!(lane.visibility, LaneVisibility::Restricted);
        assert_eq!(lane.storage, LaneStorageProfile::FullReplica);
        assert_eq!(actual.lane_catalog, actual.configured_lane_catalog);
        assert!(actual.lane_config.matches_catalog(&actual.lane_catalog));
        assert_eq!(actual.routing_policy.default_dataspace, DATASPACES[bank]);
        assert!(actual.routing_policy.rules.is_empty());
        assert_eq!(
            actual.validate_private_root_geometry(DATASPACES[1 - bank]),
            Err("private root requires exactly its signed dataspace in the physical catalog")
        );

        for (field, value) in [("visibility", "public"), ("storage", "commitment_only")] {
            let mut table = private_root_catalog(bank);
            let lane = table
                .get_mut("lane_catalog")
                .unwrap()
                .as_array_mut()
                .unwrap()[0]
                .as_table_mut()
                .unwrap();
            lane.insert(field.to_owned(), Value::String(value.to_owned()));
            let invalid = parse(table);
            assert_eq!(
                invalid.validate_private_root_geometry(DATASPACES[bank]),
                Err(
                    "private root requires its own restricted, fully replicated physical lane zero"
                ),
                "the fixture must retain the actual private-root {field} guard"
            );
        }
    }
}

pub fn key(seed: u8) -> KeyPair {
    KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
}
pub fn account(key: &KeyPair) -> AccountId {
    AccountId::new(key.public_key().clone())
}
pub fn genesis_key(index: usize) -> KeyPair {
    key(0x70 + u8::try_from(index).expect("fixture root index fits one byte"))
}
pub fn payer(index: usize) -> KeyPair {
    key(0x81 + u8::try_from(index).expect("fixture bank index fits one byte"))
}
pub fn relay(index: usize) -> KeyPair {
    key(0x91 + u8::try_from(index).expect("fixture root index fits one byte"))
}

/// Independent, bank-local Settle and Global handoff key. It has no debit grant.
pub fn recovery(index: usize) -> KeyPair {
    key(0xA1 + u8::try_from(index).expect("fixture root index fits one byte"))
}

/// Bind the public key, account and signature of each private proof reader to
/// the exact request. The listener credential is attached independently by the root.
pub(super) fn signed_proof_request(
    network: &iroha_data_model::NetworkId,
    signer: &KeyPair,
    method: reqwest::Method,
    url: reqwest::Url,
    body: Vec<u8>,
    nonce: &str,
) -> Result<reqwest::RequestBuilder> {
    use iroha::client::{
        canonical_network_request_signature_message, canonical_request_account_header_value,
        canonical_request_public_key_header_value, canonical_request_signature_header_value,
        canonical_request_timestamp_header_value,
    };

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let timestamp = now_ms()?;
    let message = canonical_network_request_signature_message(
        network, &method, &url, &body, timestamp, nonce,
    )?;
    let signature = iroha_crypto::Signature::try_new(signer.private_key(), &message)?;
    let mut request = client
        .request(method, url)
        .header("Accept", "application/x-norito")
        .header(
            "x-iroha-account",
            canonical_request_account_header_value(&account(signer))?,
        )
        .header(
            "x-iroha-public-key",
            canonical_request_public_key_header_value(signer.public_key())?,
        )
        .header(
            "x-iroha-signature",
            canonical_request_signature_header_value(&signature)?,
        )
        .header(
            "x-iroha-timestamp-ms",
            canonical_request_timestamp_header_value(timestamp)?,
        )
        .header("x-iroha-nonce", nonce);
    if !body.is_empty() {
        request = request
            .header("Content-Type", "application/x-norito")
            .body(body);
    }
    Ok(request)
}

#[test]
fn proof_reads_present_the_actual_relay_and_fee_auditor_signing_keys() -> Result<()> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use iroha::client::{
        canonical_network_request_signature_message, canonical_request_account_header_value,
    };
    use iroha_crypto::{Hash, HashOf, Signature};

    let network = iroha_data_model::NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
        Hash::new(b"private proof reader"),
    ));
    for (signer, other, method, body, nonce) in [
        (
            relay(1),
            genesis_key(1),
            reqwest::Method::POST,
            norito::encode_canonical(&1_u64)?,
            "amx-bank-cut-1",
        ),
        (
            genesis_key(1),
            relay(1),
            reqwest::Method::GET,
            Vec::new(),
            "amx-fee-audit-1",
        ),
    ] {
        let url = reqwest::Url::parse("http://127.0.0.1/v1/proof")?;
        let request = signed_proof_request(
            &network,
            &signer,
            method.clone(),
            url.clone(),
            body.clone(),
            nonce,
        )?
        .build()?;
        assert_eq!(request.method(), &method);
        assert_eq!(request.url(), &url);
        assert_eq!(
            request
                .body()
                .and_then(reqwest::Body::as_bytes)
                .unwrap_or_default(),
            body
        );
        let headers = request.headers();
        let header = |name: &str| {
            let mut values = headers.get_all(name).iter();
            let value = values.next().expect("required proof authentication header");
            assert!(values.next().is_none());
            value.to_str().unwrap()
        };
        assert!(
            header("x-iroha-account") == canonical_request_account_header_value(&account(&signer))?
        );
        assert!(
            STANDARD.decode(header("x-iroha-public-key"))? == signer.public_key().try_to_bytes()?.1
        );
        assert_eq!(header("x-iroha-nonce"), nonce);
        let timestamp = header("x-iroha-timestamp-ms").parse()?;
        let message = canonical_network_request_signature_message(
            &network, &method, &url, &body, timestamp, nonce,
        )?;
        let signature = Signature::try_from_bytes(&STANDARD.decode(header("x-iroha-signature"))?)?;
        signature.verify(signer.public_key(), &message)?;
        assert!(signature.verify(other.public_key(), &message).is_err());
    }
    Ok(())
}

pub fn fee_asset() -> AssetDefinitionId {
    AssetDefinitionId::parse_address_literal(
        &iroha_config::parameters::defaults::nexus::fees::fee_asset_id(),
    )
    .unwrap()
}
pub fn currency(index: usize) -> AssetDefinitionId {
    AssetDefinitionId::derive_from_components(
        DomainId::try_new("money", BANK_ALIASES[index]).unwrap(),
        ["usd", "eur"][index].parse().unwrap(),
    )
}
pub fn fee_intent() -> FeePaymentIntent {
    // All three signed genesis policies select Nexus-only charging. Global
    // commits no accepted PipelineGas asset; banks include gas in Nexus.
    FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            fee_asset(),
            Quantity::from(512_u32),
        )],
        None,
    )
}

pub fn service_read_role() -> iroha_data_model::role::RoleId {
    "native_amx_service_read".parse().expect("authored role ID")
}
pub fn service_admin_role() -> iroha_data_model::role::RoleId {
    "native_amx_service_admin"
        .parse()
        .expect("authored role ID")
}

#[derive(Clone, Copy)]
pub enum BankFeeProfile {
    Metered,
    /// Commit only enough for one metered Prepare in the primary account.
    ExactPrepare,
    /// Rotation test provisions the two accounts in separate paid transactions.
    UnfundedRelay,
}

impl BankFeeProfile {
    pub fn primary_funding(self) -> u32 {
        match self {
            Self::Metered => 1_000_000,
            // Signed base 1 + one instruction 1 + 128 units of native gas.
            // The fee audit checks the exact burn and absence of a residual asset.
            Self::ExactPrepare => 130,
            Self::UnfundedRelay => 0,
        }
    }

    pub fn recovery_funding(self) -> u32 {
        match self {
            Self::Metered | Self::ExactPrepare => 10_000,
            Self::UnfundedRelay => 0,
        }
    }

    fn relay_registration(self, key: &KeyPair) -> NewAccount {
        let registration = Account::new(account(key));
        match self {
            Self::Metered => registration,
            // Record the public controller for exact funding. The first
            // signature must not charge for an additional controller write.
            Self::ExactPrepare | Self::UnfundedRelay => registration
                .with_controller(Some(AccountController::single(key.public_key().clone()))),
        }
    }
}

#[test]
fn exact_fee_relay_registers_its_controller_before_the_first_prepare() {
    let key = relay(2);
    let exact = BankFeeProfile::UnfundedRelay.relay_registration(&key);
    let metered = BankFeeProfile::Metered.relay_registration(&key);
    assert_eq!(exact.id, account(&key));
    assert_eq!(metered.id, exact.id);
    assert_eq!(
        exact.controller(),
        Some(&AccountController::single(key.public_key().clone()))
    );
    assert_eq!(metered.controller(), None);
    assert_eq!(
        BankFeeProfile::ExactPrepare
            .relay_registration(&key)
            .controller(),
        exact.controller()
    );
    assert_eq!(BankFeeProfile::ExactPrepare.primary_funding(), 130);
    assert!(BankFeeProfile::ExactPrepare.recovery_funding() > 130);
    assert_eq!(BankFeeProfile::UnfundedRelay.recovery_funding(), 0);
    assert_ne!(account(&key), account(&recovery(2)));
    assert_ne!(account(&recovery(1)), account(&recovery(2)));
}

pub struct Root {
    pub network: Network,
    pub scope: SumeragiRootScope,
    pub pins: SignedGenesisPinsV1,
    pub genesis_wire: Vec<u8>,
    pub instance: [u8; 32],
    pub index: usize,
    pub fees: BankFeeProfile,
    pub relay_layer: Table,
    api_token: iroha::secrecy::SecretString,
    clients: std::collections::BTreeMap<AccountId, iroha::blocking::Client>,
}
impl Root {
    pub fn new(index: usize, parent: Option<(&Root, &[u8], &[u8])>) -> Result<Self> {
        Self::new_with_fee_profile(index, parent, BankFeeProfile::Metered)
    }
    pub fn new_with_fee_profile(
        index: usize,
        parent: Option<(&Root, &[u8], &[u8])>,
        fees: BankFeeProfile,
    ) -> Result<Self> {
        let chain = ChainId::try_from(format!("native-amx-independent-root-{index}"))?;
        let scope = parent
            .as_ref()
            .map_or(SumeragiRootScope::Global, |(parent, _, _)| {
                SumeragiRootScope::Dataspace {
                    parent_network_id: parent.network.network_id(),
                    dataspace_id: DATASPACES[index - 1],
                }
            });
        let bank = index.checked_sub(1);
        let alias = bank.map_or("universal", |bank| BANK_ALIASES[bank]);
        let domain = DomainId::try_new("money", alias)?;
        let balance_policy = if bank.is_some() {
            AssetBalancePolicy::DataspaceRestricted
        } else {
            AssetBalancePolicy::Global
        };
        let balance_scope = bank.map_or(AssetBalanceScope::Global, |bank| {
            AssetBalanceScope::Dataspace(DATASPACES[bank])
        });
        let mut instructions: Vec<InstructionBox> = vec![
            Register::account(fees.relay_registration(&relay(index))).into(),
            Register::domain(Domain::new(domain.clone())).into(),
            Register::asset_definition(AssetDefinition::numeric(
                fee_asset(),
                "Native AMX carrier fees",
                balance_policy,
                Some(domain.clone()),
            ))
            .into(),
            Grant::account_permission(
                iroha_executor_data_model::permission::parameter::CanSetParameters,
                account(&genesis_key(index)),
            )
            .into(),
            Grant::account_permission(
                iroha_executor_data_model::permission::query::CanReadAllLedgerData,
                account(&genesis_key(index)),
            )
            .into(),
        ];
        if bank.is_some() {
            instructions.push(Register::account(fees.relay_registration(&recovery(index))).into());
        }
        for (owner, amount) in [
            (account(&genesis_key(index)), 1_000_000_u32),
            (account(&relay(index)), fees.primary_funding()),
            (
                account(&recovery(index)),
                if bank.is_some() {
                    fees.recovery_funding()
                } else {
                    0
                },
            ),
        ] {
            if amount == 0 {
                continue;
            }
            instructions.push(
                Mint::asset_quantity(
                    amount,
                    AssetId::with_scope(fee_asset(), owner, balance_scope),
                )
                .into(),
            );
        }
        if let Some(bank) = bank {
            // Explicit privileged full-bank disclosure, isolated from debit consent
            // and listener credentials. Genesis-only capabilities are revocable by
            // deleting their dedicated local role, never by reissuing a token.
            instructions.extend([
                // The fee audit's ordinary asset-definition query crosses this
                // restricted route. Full-ledger disclosure and route access are
                // distinct grants; the audit authority needs both for this bank.
                Grant::account_permission(
                    iroha_executor_data_model::permission::query::CanReadRestrictedDataspace {
                        dataspace: DATASPACES[bank],
                    },
                    account(&genesis_key(index)),
                )
                .into(),
                Register::role(
                    iroha_data_model::role::Role::new(service_read_role(), account(&relay(index)))
                        .add_permission(
                            iroha_executor_data_model::permission::query::CanReadAllLedgerData,
                        ),
                )
                .into(),
                Register::role(
                    iroha_data_model::role::Role::new(
                        service_admin_role(),
                        account(&genesis_key(index)),
                    )
                    .add_permission(iroha_executor_data_model::permission::role::CanManageRoles),
                )
                .into(),
            ]);
            for bank_payer in [payer(0), payer(1)] {
                instructions.push(Register::account(Account::new(account(&bank_payer))).into());
                instructions.push(
                    Mint::asset_quantity(
                        1_000_000_u32,
                        AssetId::with_scope(fee_asset(), account(&bank_payer), balance_scope),
                    )
                    .into(),
                );
            }
            instructions.push(
                Register::asset_definition(AssetDefinition::numeric(
                    currency(bank),
                    ["Bank A USD", "Bank B EUR"][bank],
                    AssetBalancePolicy::DataspaceRestricted,
                    Some(domain),
                ))
                .into(),
            );
            instructions.push(
                Mint::asset_quantity(
                    PRINCIPAL,
                    AssetId::with_scope(currency(bank), account(&payer(bank)), balance_scope),
                )
                .into(),
            );
            let (global, executed_genesis, successor) = parent.unwrap();
            instructions.push(
                RegisterAmxParticipantV1 {
                    dataspace: DATASPACES[bank],
                    global_chain_id: global.network.chain_id().clone(),
                    global_genesis: executed_genesis.to_vec(),
                    global_successor: successor.to_vec(),
                }
                .into(),
            );
        }
        let mut context = SumeragiGenesisContextParameters::recommended();
        context.root_scope = scope;
        let mut parameters = Vec::new();
        parameters.push(Parameter::Custom(
            iroha_data_model::block::consensus::RootFeePolicy {
                fee_asset_id: fee_asset(),
                fee_sink_account_id: account(&genesis_key(index)),
                sponsor_vault_custody_account_id: account(&genesis_key(index)),
                successful_claim_fee_exempt_authorities:
                    iroha_data_model::block::consensus::RootFeeExemptions::default(),
                base_fee: Quantity::one(),
                per_byte_fee: Quantity::zero(),
                per_instruction_fee: if bank.is_some() {
                    Quantity::one()
                } else {
                    Quantity::zero()
                },
                per_gas_unit_fee: if bank.is_some() {
                    Quantity::one()
                } else {
                    Quantity::zero()
                },
            }
            .into_custom_parameter()?,
        ));
        // Author fee projection as signed genesis state, never a node-local override.
        for (name, value) in [
            (
                "ivm_gas_tech_account_id",
                norito::json!(account(&genesis_key(index)).to_string()),
            ),
            (
                "ivm_gas_accepted_assets",
                norito::json::Value::Array(if bank.is_some() {
                    vec![norito::json!(fee_asset().canonical_address())]
                } else {
                    vec![]
                }),
            ),
            (
                "ivm_gas_units_per_gas",
                norito::json::Value::Array(if bank.is_some() {
                    vec![norito::json!({
                        "asset": (fee_asset().canonical_address()), "units_per_gas": 1,
                        "twap_local_per_xor": "1", "liquidity_profile": "tier2", "volatility_class": "stable"
                    })]
                } else {
                    vec![]
                }),
            ),
        ] {
            parameters.push(Parameter::Custom(
                iroha_data_model::parameter::CustomParameter::new(
                    name.parse()?,
                    iroha_primitives::json::Json::new(value),
                ),
            ));
        }
        // This listener credential exists only in this test run's private custody.
        // It is independent of both the ledger account keys and the other roots.
        let api_token = listener_credential()?;
        let selected_chain = chain.clone();
        let selected_key = genesis_key(index);
        let selected_staking = iroha_genesis::default_staking_policy(
            fee_asset(),
            account(&selected_key),
            account(&selected_key),
        );
        let network = NetworkBuilder::new()
            .with_api_token(api_token.clone())
            .with_peers(4)
            .with_permissioned_consensus()
            .with_auto_populated_trusted_peers()
            .with_base_seed(format!("native-amx-independent-processes-{index}"))
            .with_genesis_keypair(selected_key.clone())
            .with_block_cadence(Duration::from_millis(CADENCE_MS))
            .with_peer_startup_timeout(Duration::from_mins(20))
            .with_genesis_block(move |_, entries| {
                let builder = GenesisBuilder::new_without_executor(
                    selected_chain.clone(),
                    ".",
                    iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                        iroha_crypto::Algorithm::Ed25519,
                        iroha_crypto::Algorithm::Secp256k1,
                        iroha_crypto::Algorithm::BlsNormal,
                    ])
                    .expect("explicit fixture account and validator controller policy"),
                )
                .with_staking_policy(selected_staking.clone())
                .expect("explicit fixture staking policy")
                .with_block_cadence_ms(NonZeroU64::new(CADENCE_MS).unwrap())
                .set_topology(entries)
                .with_sumeragi_context_parameters(context);
                let builder = parameters
                    .clone()
                    .into_iter()
                    .fold(builder, GenesisBuilder::append_parameter)
                    .next_transaction();
                instructions
                    .clone()
                    .into_iter()
                    .fold(builder, GenesisBuilder::append_instruction)
                    .build_raw()
                    .unwrap()
                    .with_consensus_mode(ConsensusMode::Permissioned.into())
                    .with_consensus_meta()
                    .unwrap()
                    .build_and_sign(&selected_key)
                    .unwrap()
            })
            .with_config_layer(move |layer| {
                layer.write("chain", chain.to_string()).write(
                    ["nexus", "storage", "local_budget_bytes"],
                    1024_i64 * 1024 * 1024,
                );

                if let Some(bank) = bank {
                    let mut catalog = private_root_catalog(bank);
                    for name in ["lane_catalog", "dataspace_catalog", "routing_policy"] {
                        layer.write(
                            ["nexus", name],
                            catalog
                                .remove(name)
                                .expect("authored private catalog field"),
                        );
                    }
                }
            })
            .build();
        Self::from_network(index, network, ConsensusMode::Permissioned, api_token, fees)
    }
    pub fn from_network(
        index: usize,
        network: Network,
        mode: ConsensusMode,
        api_token: iroha::secrecy::SecretString,
        fees: BankFeeProfile,
    ) -> Result<Self> {
        let scope = iroha_genesis::signed_genesis_consensus_metadata(&network.genesis().0)?
            .sumeragi_context
            .root_scope;
        let genesis_wire = network.genesis().0.encode_wire()?;
        let mut roster = network
            .topology_entries()
            .iter()
            .map(|entry| entry.peer.clone())
            .collect::<Vec<_>>();
        roster.sort();
        let pins = SignedGenesisPinsV1 {
            chain_id: network.chain_id().to_string(),
            network_id: network.network_id(),
            genesis_hash: network.genesis().0.hash(),
            signed_genesis_sha256: Sha256::digest(&genesis_wire).into(),
            genesis_public_key: genesis_key(index).public_key().clone(),
            roster,
            mode,
        };
        authenticate_signed_genesis_v1(&genesis_wire, &pins)?;
        let instance = scope
            .instance_id(
                &iroha_core::sumeragi::crypto::BlsCrypto::new(),
                network.network_id(),
                network.chain_id().as_str(),
            )?
            .0;
        let clients = [genesis_key(index), relay(index), payer(0), payer(1)]
            .into_iter()
            .chain(matches!(scope, SumeragiRootScope::Dataspace { .. }).then(|| recovery(index)))
            .map(|key| {
                (
                    account(&key),
                    network.validators()[0].client_for(&account(&key), key.private_key().clone()),
                )
            })
            .collect();
        Ok(Self {
            clients,
            fees,
            api_token,
            network,
            scope,
            pins,
            genesis_wire,
            instance,
            index,
            relay_layer: Table::new(),
        })
    }
    pub fn authenticate_http(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        request.header("X-API-Token", self.api_token.expose_secret())
    }
    pub async fn assert_listener_authentication(&self, foreign: &Root) -> Result<()> {
        ensure!(
            self.api_token.expose_secret() != foreign.api_token.expose_secret(),
            "independent roots require distinct runtime listener credentials"
        );
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        for route in ["status", "v1/sumeragi/status"] {
            let url = format!(
                "{}/{route}",
                self.network.validators()[0]
                    .torii_url()
                    .trim_end_matches('/')
            );
            for credential in [
                None,
                Some("deliberately-wrong-listener-credential"),
                Some(foreign.api_token.expose_secret()),
            ] {
                let mut request = http
                    .get(&url)
                    .header("Accept", "application/json")
                    .timeout(Duration::from_secs(10));
                if let Some(credential) = credential {
                    request = request.header("X-API-Token", credential);
                }
                let response = request.send().await?;
                ensure!(
                    response.status() == reqwest::StatusCode::UNAUTHORIZED,
                    "root {} {route} must refuse missing, wrong and other-root credentials",
                    self.index
                );
                ensure!(
                    response
                        .headers()
                        .get("www-authenticate")
                        .and_then(|value| value.to_str().ok())
                        == Some("IrohaApiToken realm=\"torii\"")
                );
                let bytes = response.bytes().await?;
                let body: norito::json::Value = norito::json::from_slice(&bytes)?;
                ensure!(
                    body.get("code").and_then(norito::json::Value::as_str)
                        == Some("api_token_required")
                );
            }
        }
        // These are the actual retained readiness/diagnostic clients, including
        // the operator signature needed by the consensus-status endpoint.
        for peer in self.network.validators() {
            let client = peer.client();
            let status =
                status_poll::read_once(client.client().torii_request_timeout(), || peer.status())
                    .await?;
            ensure!(status.blocks >= 1);
        }
        let client = self.network.validators()[0].client();
        iroha_test_network::read_on_dedicated_thread(move || client.client().get_sumeragi_status())
            .await?;
        Ok(())
    }
    pub fn client(&self, signer: &KeyPair) -> iroha::blocking::Client {
        self.clients
            .get(&account(signer))
            .expect("fixture signer was constructed outside the async runtime")
            .clone()
    }
    pub fn verifier(&self) -> Result<SumeragiFinalityVerifier> {
        let selected = authenticate_signed_genesis_v1(&self.genesis_wire, &self.pins)?;
        Ok(SumeragiFinalityVerifier::new(
            selected.block(),
            &self.pins.chain_id,
            selected.validators().to_vec(),
        )?)
    }
    pub fn registry(&self) -> Result<RegisterAmxDataspaceV1> {
        let SumeragiRootScope::Dataspace { dataspace_id, .. } = self.scope else {
            return Err(eyre!(
                "only an independently signed bank root has a participant registration"
            ));
        };
        Ok(RegisterAmxDataspaceV1 {
            dataspace: dataspace_id,
            instance: self.instance,
            anchor: norito::encode_canonical(
                &authenticated_genesis(&self.network.genesis().0)?
                    .into_parts()
                    .0,
            )?,
        })
    }
    async fn restart_peer_until(
        &self,
        with_relay: bool,
        deadline: tokio::time::Instant,
    ) -> Result<()> {
        let peer = &self.network.validators()[0];
        restart_service_until(
            self.index,
            deadline,
            peer.shutdown(),
            // Spawn completion is not HTTP readiness. With no genesis argument,
            // this existing owner requires ServerStarted for the current run;
            // its Kura bootstrap fallback cannot authorize a restart.
            async {
                peer.start_checked(
                    self.network
                        .config_layers_for_peer(peer)
                        .chain(with_relay.then_some(Cow::Borrowed(&self.relay_layer))),
                    None,
                )
                .await
            },
            || peer.is_running(),
        )
        .await
    }
    pub async fn restart_service(&self) -> Result<()> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        self.restart_peer_until(true, deadline).await
    }
    pub async fn pause_service(&self) -> Result<()> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        self.restart_peer_until(false, deadline).await
    }
    pub async fn restart_all(&self) -> Result<()> {
        let client = self.client(&relay(self.index));
        let height = status_poll::read_once(client.client().torii_request_timeout(), || async {
            client.client().status().get().await.map_err(Into::into)
        })
        .await?
        .blocks;
        self.network.shutdown().await;
        self.restart_stopped_from(height, &self.relay_layer).await
    }

    pub(crate) async fn restart_stopped_from(&self, height: u64, layer: &Table) -> Result<()> {
        // A stopped root always replays retained genesis. Configure its owner
        // once, with an empty layer if the relay must remain paused.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        let validators = self.network.validators();
        // Subscribe while the original processes are stopped. Only events
        // from the new run can appear in this diagnostic.
        let events = validators
            .iter()
            .take(4)
            .map(|peer| peer.events())
            .collect::<Vec<_>>();
        restart_until(
            self.index,
            height,
            deadline,
            validators.len(),
            self.network.restart_with_first_validator_layer(layer),
            || {
                events
                    .into_iter()
                    .enumerate()
                    .map(|(index, events)| {
                        let running = validators[index].is_running();
                        format!("{index} running={running} {}", startup_observation(events))
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            },
            |index| validators[index].status(),
        )
        .await
    }
}

// Keep shutdown and fresh HTTP readiness on the same clock. The running
// flag is diagnostic only and cannot substitute for the new server event.
async fn restart_service_until(
    root: usize,
    deadline: tokio::time::Instant,
    shutdown: impl std::future::Future<Output = ()>,
    startup: impl std::future::Future<Output = Result<()>>,
    running: impl FnOnce() -> bool,
) -> Result<()> {
    use eyre::WrapErr as _;
    use tokio::time::{Instant, timeout_at};

    // timeout_at polls the inner future first. A ready result on the deadline
    // must neither launch a new process nor authorize a late observation.
    let started = Instant::now();
    let shutdown_error = || format!("root {root} restart deadline during peer shutdown");
    ensure!(started < deadline, "{}", shutdown_error());
    timeout_at(deadline, shutdown)
        .await
        .wrap_err_with(shutdown_error)?;
    let stopped = Instant::now();
    ensure!(stopped < deadline, "{}", shutdown_error());
    let readiness_error = || {
        format!(
            "root {root} peer did not reach HTTP readiness within the restart phase (shutdown_ms={}, startup_ms={}, running={})",
            (stopped - started).as_millis(),
            stopped.elapsed().as_millis(),
            running()
        )
    };
    match timeout_at(deadline, startup).await {
        Ok(Ok(())) if Instant::now() >= deadline => Err(eyre!("{}", readiness_error())),
        outcome => outcome.wrap_err_with(readiness_error)?,
    }
}

// Never issue a new request, wait for an event, or infer applied State from
// process liveness. Bound the snapshot even if the sender is still publishing.
fn startup_observation(mut events: tokio::sync::broadcast::Receiver<PeerLifecycleEvent>) -> String {
    use tokio::sync::broadcast::error::TryRecvError;

    let mut last = None;
    let mut http_seen = false;
    let mut lost = 0_u64;
    let mut closed = false;
    // One lag notification plus at most the peer channel's 32 retained events.
    for _ in 0..=32 {
        match events.try_recv() {
            Ok(event) => {
                http_seen |= matches!(event, PeerLifecycleEvent::ServerStarted);
                last = Some(event);
            }
            Err(TryRecvError::Lagged(n)) => lost = lost.saturating_add(n),
            Err(TryRecvError::Closed) => {
                closed = true;
                break;
            }
            Err(TryRecvError::Empty) => break,
        }
    }
    format!("http_seen={http_seen} last={last:?} lost={lost} closed={closed}")
}

// Kura can expose the original tip before replay publishes the applied State.
// Status only schedules proof reads. The independent verifier remains authority.
async fn restart_until<T, F>(
    root: usize,
    height: u64,
    deadline: tokio::time::Instant,
    validators: usize,
    startup: impl std::future::Future<Output = Result<T>> + Send,
    observation: impl FnOnce() -> String + Send,
    read: impl Fn(usize) -> F + Send + Sync,
) -> Result<()>
where
    F: std::future::Future<Output = Result<iroha_torii_shared::status::Status>> + Send,
{
    use eyre::WrapErr as _;
    use tokio::time::Instant;

    ensure!(
        validators == 4,
        "root {root} requires four original validators"
    );
    let startup_error = || {
        format!(
            "root {root} restart deadline during validator startup before checking State height {height}, validators [{}]",
            observation()
        )
    };
    // timeout_at polls even an already-expired inner future. Do not start
    // validators after expiry or attribute a late success to State replay.
    if Instant::now() >= deadline {
        return Err(eyre!("{}", startup_error()));
    }
    match tokio::time::timeout_at(deadline, startup).await {
        Ok(Ok(_)) if Instant::now() >= deadline => return Err(eyre!("{}", startup_error())),
        result => {
            result.wrap_err_with(startup_error)??;
        }
    }
    // Each read owns its typed refusal and the same absolute deadline. An
    // enclosing timeout here could replace a retained StateBusy with Elapsed.
    let mut heights = Vec::new();
    while Instant::now() < deadline {
        let reads = (0..validators).map(|index| {
            let read = &read;
            async move {
                let status = status_poll::read_until(deadline, || read(index))
                    .await
                    .wrap_err_with(|| {
                        format!("root {root} validator {index} failed to report applied State height {height} after startup")
                    })?;
                Ok::<_, eyre::Report>(status.blocks)
            }
        });
        heights = futures_util::future::try_join_all(reads).await?;
        if Instant::now() >= deadline {
            break;
        }
        if heights.iter().all(|observed| *observed >= height) {
            return Ok(());
        }
        tokio::time::sleep_until((Instant::now() + Duration::from_millis(200)).min(deadline)).await;
    }
    Err(eyre!(
        "root {root} restart deadline waiting for applied State height {height} after startup, last validator heights {heights:?}"
    ))
}

#[cfg(test)]
mod restart_tests {
    use std::{
        future,
        sync::atomic::{AtomicUsize, Ordering},
    };

    use iroha_torii_shared::status::Status;
    use tokio::time::{Instant, sleep};

    use super::*;

    #[test]
    fn validator_startup_observations_are_fresh_and_distinguish_loss_from_http() {
        let (tx, _) = tokio::sync::broadcast::channel(2);
        let previous = tx.subscribe();
        tx.send(PeerLifecycleEvent::ServerStarted).unwrap();
        let fresh = tx.subscribe();
        assert!(startup_observation(previous).contains("http_seen=true"));
        assert!(startup_observation(fresh).contains("http_seen=false last=None"));
        let delayed = tx.subscribe();
        tx.send(PeerLifecycleEvent::Spawned).unwrap();
        tx.send(PeerLifecycleEvent::ServerStarted).unwrap();
        tx.send(PeerLifecycleEvent::Killed).unwrap();
        drop(tx);
        assert_eq!(
            startup_observation(delayed),
            "http_seen=true last=Some(Killed) lost=1 closed=true"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn expired_validator_startup_never_spawns_or_enters_state_polling() {
        for expired in [true, false] {
            let deadline = Instant::now()
                + if expired {
                    Duration::ZERO
                } else {
                    Duration::from_secs(1)
                };
            let error = restart_until(
                0,
                6,
                deadline,
                4,
                async {
                    assert!(!expired, "cannot start when already expired");
                    tokio::time::sleep_until(deadline).await;
                    Ok(())
                },
                || "2 running=true http_seen=false".into(),
                |_| async { panic!("late startup cannot poll State") },
            )
            .await
            .unwrap_err();
            assert!(error.to_string().contains("during validator startup"));
            assert!(error.to_string().contains("2 running=true http_seen=false"));
            assert_eq!(Instant::now(), deadline);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn service_restart_reports_the_expired_phase_without_resetting_its_deadline() {
        let deadline = Instant::now() + Duration::from_secs(1);
        let error = restart_service_until(
            0,
            deadline,
            future::pending(),
            async { panic!("cannot start before shutdown") },
            || panic!("no new process to inspect"),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("during peer shutdown"));
        assert!(error.is::<tokio::time::error::Elapsed>());
        assert_eq!(Instant::now(), deadline);

        let deadline = Instant::now() + Duration::from_secs(1);
        let error = restart_service_until(
            1,
            deadline,
            sleep(Duration::from_millis(300)),
            future::pending(),
            || true,
        )
        .await
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("shutdown_ms=300, startup_ms=700, running=true")
        );
        assert!(error.is::<tokio::time::error::Elapsed>());
        assert_eq!(Instant::now(), deadline);
        restart_service_until(
            2,
            Instant::now() + Duration::from_secs(1),
            future::ready(()),
            future::ready(Ok(())),
            || panic!("successful startup needs no diagnostic"),
        )
        .await
        .unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_ready_restart_phase_cannot_win_a_tie_with_its_deadline() {
        let deadline = Instant::now() + Duration::from_secs(1);
        let error = restart_service_until(
            1,
            deadline,
            tokio::time::sleep_until(deadline),
            async { panic!("late shutdown must not start a replacement") },
            || panic!("no replacement to inspect"),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("during peer shutdown"));
        assert_eq!(Instant::now(), deadline);

        let deadline = Instant::now() + Duration::from_secs(1);
        let error = restart_service_until(
            2,
            deadline,
            future::ready(()),
            async {
                tokio::time::sleep_until(deadline).await;
                Ok(())
            },
            || true,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("startup_ms=1000, running=true"));
        assert_eq!(Instant::now(), deadline);
    }

    #[tokio::test(start_paused = true)]
    async fn restart_checks_all_four_validators_concurrently_until_the_last_catches_up() {
        let barrier = tokio::sync::Barrier::new(4);
        let calls = [const { AtomicUsize::new(0) }; 4];
        let start = Instant::now();
        restart_until(
            0,
            5,
            start + Duration::from_secs(2),
            4,
            future::ready(Ok(())),
            || panic!("successful startup needs no diagnostic"),
            |index| {
                let barrier = &barrier;
                let call = &calls[index];
                async move {
                    barrier.wait().await;
                    let previous = call.fetch_add(1, Ordering::Relaxed);
                    Ok(Status {
                        blocks: if index == 3 && previous == 0 { 4 } else { 5 },
                        ..Status::default()
                    })
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(calls.map(AtomicUsize::into_inner), [2; 4]);
        assert_eq!(start.elapsed(), Duration::from_millis(200));
    }

    #[tokio::test(start_paused = true)]
    async fn restart_distinguishes_startup_timeout_from_incomplete_state_replay() {
        let deadline = Instant::now() + Duration::from_secs(1);
        let error = tokio::spawn(restart_until(
            0,
            5,
            deadline,
            4,
            future::pending::<Result<()>>(),
            || "3 running=true http_seen=false".into(),
            |_| async { panic!("cannot poll State before startup") },
        ))
        .await
        .expect("restart task must complete without panicking")
        .unwrap_err();
        assert!(error.to_string().contains("during validator startup"));
        assert!(error.to_string().contains("3 running=true http_seen=false"));
        assert!(error.is::<tokio::time::error::Elapsed>());
        assert_eq!(Instant::now(), deadline);

        let deadline = Instant::now() + Duration::from_secs(1);
        let error = restart_until(
            1,
            5,
            deadline,
            4,
            async {
                sleep(Duration::from_millis(900)).await;
                Ok(())
            },
            || panic!("successful startup needs no diagnostic"),
            |index| {
                future::ready(Ok(Status {
                    blocks: if index == 2 { 4 } else { 5 },
                    ..Status::default()
                }))
            },
        )
        .await
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("applied State height 5 after startup")
        );
        assert!(error.to_string().contains("[5, 5, 4, 5]"));
        assert_eq!(Instant::now(), deadline);
    }

    #[tokio::test(start_paused = true)]
    async fn restart_retains_typed_status_refusal_at_shared_deadline() {
        let deadline = Instant::now() + Duration::from_secs(2);
        let error = restart_until(
            2,
            3,
            deadline,
            4,
            async {
                sleep(Duration::from_secs(1)).await;
                Ok(())
            },
            || panic!("successful startup needs no diagnostic"),
            |index| async move {
                if index == 1 {
                    return Err(iroha::Error::StatusUnavailable {
                        reason: Some(iroha::StatusFailureReason::StateBusy),
                        retry_after: Some(Duration::from_secs(30)),
                    }
                    .into());
                }
                Ok(Status {
                    blocks: 3,
                    ..Status::default()
                })
            },
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("root 2 validator 1"));
        assert!(matches!(
            error.downcast_ref::<iroha::Error>(),
            Some(iroha::Error::StatusUnavailable {
                reason: Some(iroha::StatusFailureReason::StateBusy),
                ..
            })
        ));
        assert_eq!(Instant::now(), deadline);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn service_restart_refuses_uninitialized_validators_before_spawn() {
    let network = NetworkBuilder::new().with_peers(4).build();
    let error = network
        .restart_with_first_validator_layer(&Table::new())
        .await
        .err()
        .expect("a service restart cannot bootstrap a fresh network");
    assert!(error.to_string().contains("retained genesis"));
    assert!(network.all_peers().all(|peer| !peer.is_running()));
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn write_relay_account(
    root: &Root,
    directory: &Path,
    ttl_ms: i64,
    role: &str,
    signer: &KeyPair,
) -> Result<std::path::PathBuf> {
    let key_path = directory.join(format!("{role}-{}.key", root.index));
    write_private(
        &key_path,
        iroha_crypto::ExposedPrivateKey(signer.private_key().clone())
            .to_string()
            .as_bytes(),
    )?;
    let account_path = directory.join(format!("{role}-{}.toml", root.index));
    let account_config = Table::new()
        .write("api_token", root.api_token.expose_secret())
        .write("chain", root.network.chain_id().to_string())
        .write("network_id", root.network.network_id().to_string())
        .write("torii_url", root.network.validators()[0].torii_url())
        .write(
            ["account", "chain_discriminant"],
            i64::from(iroha_data_model::account::address::chain_discriminant()),
        )
        .write(["account", "public_key"], signer.public_key().to_string())
        .write(
            ["account", "private_key_file"],
            key_path.to_string_lossy().into_owned(),
        )
        .write(["transaction", "time_to_live_ms"], ttl_ms)
        .write(["transaction", "status_timeout_ms"], 120_000_i64)
        .write("torii_request_timeout_ms", 60_000_i64);
    write_private(&account_path, toml::to_string(&account_config)?.as_bytes())?;
    Ok(account_path)
}

pub fn route_with_ttl(root: &Root, directory: &Path, ttl_ms: i64) -> Result<Table> {
    let signer = relay(root.index);
    let account_path = write_relay_account(root, directory, ttl_ms, "relay", &signer)?;
    let genesis_path = directory.join(format!("root-{}.nrt", root.index));
    write_private(&genesis_path, &root.genesis_wire)?;
    let mut route = Table::new()
        .write("network_id", root.network.network_id().to_string())
        .write("chain_id", root.network.chain_id().to_string())
        .write("authority", account(&signer).to_string())
        .write(
            "account_config",
            account_path.to_string_lossy().into_owned(),
        )
        .write(
            "signed_genesis",
            genesis_path.to_string_lossy().into_owned(),
        )
        .write(
            "signed_genesis_sha256",
            hex::encode(root.pins.signed_genesis_sha256),
        )
        .write(
            "genesis_public_key",
            root.pins.genesis_public_key.to_string(),
        )
        .write("fee_payment_json", norito::json::to_json(&fee_intent())?);
    if matches!(root.scope, SumeragiRootScope::Dataspace { .. }) {
        let signer = recovery(root.index);
        let path = write_relay_account(root, directory, ttl_ms, "recovery", &signer)?;
        route = route
            .write("recovery_authority", account(&signer).to_string())
            .write(
                "recovery_account_config",
                path.to_string_lossy().into_owned(),
            );
    }
    route = route.write("scope_json", norito::json::to_json(&root.scope)?);
    Ok(route)
}

pub fn service(directory: &Path, index: usize, routes: Vec<Table>) -> Table {
    Table::new()
        .write(
            ["amx_relay", "journal_dir"],
            directory
                .join(format!("workflow-{index}"))
                .to_string_lossy()
                .into_owned(),
        )
        .write(["amx_relay", "poll_interval_ms"], 200_i64)
        .write(["amx_relay", "max_source_heights_per_pass"], 32_i64)
        .write(["amx_relay", "max_finality_proof_reads"], 64_i64)
        .write(
            ["amx_relay", "routes"],
            routes.into_iter().map(Value::Table).collect::<Vec<_>>(),
        )
}

// Listener admission is runtime-only, independent of account and consensus keys.
pub fn listener_credential() -> Result<iroha::secrecy::SecretString> {
    Ok(iroha::secrecy::SecretString::new(hex::encode(
        Sha256::digest(
            KeyPair::try_random_with_algorithm(Algorithm::Ed25519)?
                .public_key()
                .to_string()
                .as_bytes(),
        ),
    )))
}
