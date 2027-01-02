//! Authenticate the exact empty Orchard pool, reserve custody and root history at one
//! certified Global height. These rows do not identify the transaction that created them.
use crate::state_rows::{PyStateProofSchema, finality_page, invalid};
use crate::*;
use iroha_core_privacy::{
    ironwood_state_rows::ironwood_successor_codec_v1,
    privacy_state::{
        PrivacyCommitmentKeyV1, PrivacyOrchardPoolStateV1, PrivacyPublicReserveOwnerV1,
        PrivacyRootHeadKeyV1, PrivacyRootHeadRecordV1, PrivacyRootKeyV1, PrivacyRootProvenanceV1,
        PrivacyStateItemRecordV1,
    },
};
use iroha_data_model::{
    isi::privacy::BootstrapPrivacyOrchardPoolV1,
    privacy::{PrivacyRootRoleV1, PrivacyRuntimeNamespaceV1},
    runtime::definition::SchemaV1,
    sumeragi_finality::{
        KeyedStateRowsV1, MAX_STATE_ROWS_FRAME_BYTES_V1, SelectedStateSchemaV1,
        keyed_schema::TableShape, keyed_state::StateKeyV1,
    },
};
use norito::codec::Encode;

const COMMITMENTS: &str = "world.privacy_commitments";
const HEADS: &str = "world.privacy_root_heads";
const ROOTS: &str = "world.privacy_roots";

fn codec_name<T: norito::NoritoSchema>() -> String {
    format!(
        "norito:{}@{}.{}.{}",
        T::nominal_name(),
        norito::core::VERSION_MAJOR,
        norito::core::VERSION_MINOR,
        norito::core::default_encode_flags()
    )
}

// The pinned digest authenticates the selected profile and directory. Only these compiled
// types can interpret the three tables. The governed Ironwood extension preserves Orchard
// records and changes all six codec identities together.
fn check_layout(schema: &SelectedStateSchemaV1) -> Result<(), NativeValidationError> {
    let mut extended = None;
    for (table, key, value) in [
        (
            COMMITMENTS,
            codec_name::<PrivacyCommitmentKeyV1>(),
            codec_name::<PrivacyStateItemRecordV1>(),
        ),
        (
            HEADS,
            codec_name::<PrivacyRootHeadKeyV1>(),
            codec_name::<PrivacyRootHeadRecordV1>(),
        ),
        (
            ROOTS,
            codec_name::<PrivacyRootKeyV1>(),
            codec_name::<PrivacyRootProvenanceV1>(),
        ),
    ] {
        let (_, descriptor) = schema.table(table).ok_or_else(invalid)?;
        if descriptor.shape() != TableShape::Table {
            return Err(invalid());
        }
        for (selected, base) in [
            (descriptor.key_schema(), key),
            (descriptor.value_schema(), value),
        ] {
            let successor = selected != base;
            if extended.is_some_and(|prior| prior != successor) {
                return Err(invalid());
            }
            extended = Some(successor);
            if successor {
                let expected =
                    ironwood_successor_codec_v1(&SchemaV1::Codec(base)).map_err(|_| invalid())?;
                if !matches!(expected, SchemaV1::Codec(name) if name == selected) {
                    return Err(invalid());
                }
            }
        }
    }
    Ok(())
}

struct OrchardBootstrap {
    namespace: PrivacyRuntimeNamespaceV1,
    state: PrivacyOrchardPoolStateV1,
    reserve: AssetId,
}

enum Row {
    Pool,
    Custody,
    Head,
    Root,
}

impl OrchardBootstrap {
    fn selected(
        chain_discriminant: u16,
        pool_id_hex: &str,
        asset_definition_id: &str,
        reserve_account: &str,
    ) -> Result<Self, NativeValidationError> {
        let _guard = ChainDiscriminantGuard::enter(chain_discriminant);
        // Share the instruction builder's canonical pool, asset, scope and I105 checks.
        let instruction = privacy_wallet_worker::orchard_pool_instruction(
            pool_id_hex,
            asset_definition_id,
            reserve_account,
            chain_discriminant,
        )
        .map_err(|_| invalid())?;
        let bootstrap = &instruction
            .as_any()
            .downcast_ref::<BootstrapPrivacyOrchardPoolV1>()
            .ok_or_else(invalid)?
            .bootstrap;
        let state =
            PrivacyOrchardPoolStateV1::bootstrap(bootstrap.clone()).map_err(|_| invalid())?;
        let reserve = AssetId::with_scope(
            bootstrap.asset_definition_id.clone(),
            bootstrap.reserve_account.clone(),
            AssetBalanceScope::Global,
        );
        Ok(Self {
            namespace: bootstrap.namespace(),
            state,
            reserve,
        })
    }

    fn rows(&self) -> Result<[(StateKeyV1, Row); 4], NativeValidationError> {
        let role = PrivacyRootRoleV1::NoteCommitmentAnchor;
        let pool =
            PrivacyCommitmentKeyV1::orchard_pool_state(self.namespace).map_err(|_| invalid())?;
        let custody = PrivacyCommitmentKeyV1::public_reserve_custody(
            self.namespace.protocol_id(),
            &self.reserve,
        )
        .map_err(|_| invalid())?;
        let head = PrivacyRootHeadKeyV1::new(self.namespace, role).map_err(|_| invalid())?;
        let root =
            PrivacyRootKeyV1::new(self.namespace, role, self.state.epoch(), self.state.root())
                .map_err(|_| invalid())?;
        let position = |table: &str, key| StateKeyV1 {
            table: table.into(),
            key,
        };
        let mut rows = [
            (position(COMMITMENTS, pool.encode()), Row::Pool),
            (position(COMMITMENTS, custody.encode()), Row::Custody),
            (position(HEADS, head.encode()), Row::Head),
            (position(ROOTS, root.encode()), Row::Root),
        ];
        rows.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        Ok(rows)
    }

    // Require byte-for-byte equality with the records the consensus bootstrap writes.
    // This excludes absent rows, funded custody, successor heads and substituted provenance.
    fn value(&self, row: Row, admission_height: u64) -> Result<Vec<u8>, NativeValidationError> {
        let bootstrap_digest = self.state.bootstrap_digest();
        let provenance = || {
            PrivacyRootProvenanceV1::orchard_pool_bootstrap(bootstrap_digest, admission_height)
                .map_err(|_| invalid())
        };
        Ok(match row {
            Row::Pool => PrivacyStateItemRecordV1::orchard_pool_state(self.state.clone())
                .map_err(|_| invalid())?
                .encode(),
            Row::Custody => PrivacyStateItemRecordV1::public_reserve_custody(
                self.reserve.clone(),
                PrivacyPublicReserveOwnerV1::Orchard {
                    namespace: self.namespace,
                    bootstrap_digest,
                },
            )
            .map_err(|_| invalid())?
            .encode(),
            Row::Head => PrivacyRootHeadRecordV1::new(
                self.state.epoch(),
                self.state.root(),
                provenance()?,
                None,
                1,
            )
            .map_err(|_| invalid())?
            .encode(),
            Row::Root => provenance()?.encode(),
        })
    }
}

/// Derive the four ordered, public State keys from independently chosen Orchard parameters.
#[pyfunction]
#[pyo3(name = "orchard_bootstrap_rows_request_v1")]
pub(super) fn orchard_bootstrap_rows_request_v1_py(
    #[pyo3(from_py_with = exact_chain_discriminant)] chain_discriminant: u16,
    pool_id_hex: &str,
    asset_definition_id: &str,
    reserve_account: &str,
) -> PyResult<String> {
    let rows = OrchardBootstrap::selected(
        chain_discriminant,
        pool_id_hex,
        asset_definition_id,
        reserve_account,
    )
    .and_then(|selection| selection.rows())
    .map_err(NativeValidationError::into_py)?;
    let rows = rows.map(|(position, _)| {
        norito::json!({
            "table": (position.table), "key_hex": (hex::encode(position.key))
        })
    });
    norito::json::to_json(&norito::json!({"rows": (rows.to_vec())}))
        .map_err(|_| invalid().into_py())
}

fn exact_height(value: &Bound<'_, PyAny>) -> PyResult<u64> {
    if !value.is_exact_instance_of::<pyo3::types::PyInt>() {
        return Err(PyTypeError::new_err("height must be an exact integer"));
    }
    value.extract()
}

/// Verify an initial Orchard State and its recorded admission height under the exact
/// selected schema and certified Global block. No transaction or signer is inferred.
#[pyfunction]
#[pyo3(name = "verify_orchard_bootstrap_rows_v1")]
#[expect(
    clippy::too_many_arguments,
    reason = "PyO3 exposes the named Python arguments and its interpreter token as separate Rust parameters"
)]
pub(super) fn verify_orchard_bootstrap_rows_v1_py(
    py: Python<'_>,
    proof: &[u8],
    schema: &PyStateProofSchema,
    checkpoint_hex: &str,
    proof_frames_hex: Vec<String>,
    network_id_hex: &str,
    #[pyo3(from_py_with = exact_height)] height: u64,
    #[pyo3(from_py_with = exact_height)] admission_height: u64,
    #[pyo3(from_py_with = exact_chain_discriminant)] chain_discriminant: u16,
    pool_id_hex: &str,
    asset_definition_id: &str,
    reserve_account: &str,
) -> PyResult<String> {
    py.detach(|| {
        if proof.is_empty()
            || proof.len() > MAX_STATE_ROWS_FRAME_BYTES_V1
            || !(2..=height).contains(&admission_height)
        {
            return Err(invalid());
        }
        check_layout(&schema.0)?;
        let selection = OrchardBootstrap::selected(
            chain_discriminant,
            pool_id_hex,
            asset_definition_id,
            reserve_account,
        )?;
        let (keys, roles): (Vec<_>, Vec<_>) = selection.rows()?.into_iter().unzip();
        let page = finality_page(checkpoint_hex, &proof_frames_hex, network_id_hex)?;
        if page.tip().height() != height {
            return Err(invalid());
        }
        let proof: KeyedStateRowsV1 = norito::decode_canonical_for_admission(
            proof,
            norito::canonical_decode_limits(proof.len()),
        )
        .map_err(|_| invalid())?;
        proof
            .verify(page.tip(), &schema.0, &keys)
            .map_err(|_| invalid())?;
        for (row, role) in proof.rows.iter().zip(roles) {
            if row.value.as_deref() != Some(selection.value(role, admission_height)?.as_slice()) {
                return Err(invalid());
            }
        }
        let state = selection.state;
        norito::json::to_json(&norito::json!({
            "network_id_hex": network_id_hex,
            "height": height,
            "admission_height": admission_height,
            "chain_discriminant": chain_discriminant,
            "pool_id_hex": pool_id_hex,
            "asset_definition_id": asset_definition_id,
            "reserve_account": reserve_account,
            "bootstrap_digest_hex": (hex::encode(state.bootstrap_digest().as_bytes())),
            "root_hex": (hex::encode(state.root().as_bytes())),
            "epoch": (state.epoch()),
            "leaf_count": (state.tree_size()),
            "public_balance_scope": "Global",
            "schema_hash_hex": (hex::encode(proof.schema_hash)),
            "block_hash_hex": (hex::encode(proof.block_hash.as_ref()))
        }))
        .map_err(|_| invalid())
    })
    .map_err(NativeValidationError::into_py)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_core::{
        state::{World, WorldReadOnly},
        sumeragi::{
            finality::{build_checkpoint, build_proof},
            test_chain::{CertifiedTestChain, TestChainConfig},
        },
    };
    use iroha_data_model::{Registrable, privacy::PrivacyPoolIdV1};
    use iroha_model_base::domain::DomainId;
    use norito::json::Value;

    const PREFIX: u16 = 369;
    const POOL: [u8; 32] = [0xab; 32];

    fn account(seed: u8) -> (KeyPair, AccountId) {
        let key = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
        let id = AccountId::new(key.public_key().clone());
        (key, id)
    }

    fn asset(name: &str) -> AssetDefinitionId {
        AssetDefinitionId::derive_from_components(
            DomainId::try_new("orchard", "universal").unwrap(),
            name.parse().unwrap(),
        )
    }

    fn request_keys(pool: &str, asset: &str, reserve: &str) -> Vec<(String, Vec<u8>)> {
        let encoded = orchard_bootstrap_rows_request_v1_py(PREFIX, pool, asset, reserve).unwrap();
        let request: Value = norito::json::from_str(&encoded).unwrap();
        let keys = request
            .get("rows")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row.get("table").unwrap().as_str().unwrap().to_owned(),
                    hex::decode(row.get("key_hex").unwrap().as_str().unwrap()).unwrap(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(keys.len(), 4);
        assert!(keys.windows(2).all(|pair| pair[0] < pair[1]));
        keys
    }

    #[test]
    fn selectors_require_canonical_public_inputs() {
        let reserve = account(0x22).1.to_i105_for_discriminant(PREFIX).unwrap();
        let asset = asset("cash").to_string();
        let pool = hex::encode(POOL);
        let select =
            |prefix, p: &str, a: &str, r: &str| OrchardBootstrap::selected(prefix, p, a, r);
        assert!(select(PREFIX, &pool, &asset, &reserve).is_ok());
        assert!(select(PREFIX, &pool.to_uppercase(), &asset, &reserve).is_err());
        assert!(select(PREFIX, &"00".repeat(32), &asset, &reserve).is_err());
        assert!(select(PREFIX, &pool, &format!(" {asset}"), &reserve).is_err());
        assert!(select(PREFIX, &pool, &asset, &format!("{reserve} ")).is_err());
        assert!(select(PREFIX + 1, &pool, &asset, &reserve).is_err());
    }

    fn certified_pool(extended: bool) -> (CertifiedTestChain, String, String) {
        let (signer, authority) = account(0x21);
        let (_, reserve) = account(0x22);
        let mut world = World::with(
            [Domain::new(DomainId::try_new("orchard", "universal").unwrap()).build(&authority)],
            [
                Account::new(authority.clone()).build(&authority),
                Account::new(reserve.clone()).build(&authority),
            ],
            [AssetDefinition::numeric(
                asset("cash"),
                "Orchard fixture",
                AssetBalancePolicy::Global,
                None,
            )
            .build(&authority)],
        );
        if extended {
            iroha_core::runtime::ironwood::install_for_test(&mut world);
        }
        iroha_core::runtime::keyed_state::install_for_test(&mut world);
        let mut config = TestChainConfig::new(world, 1_000);
        config.genesis_instructions = vec![
            Grant::account_permission(
                Permission::new(
                    "CanEnactGovernance".parse().unwrap(),
                    iroha_primitives::json::Json::default(),
                ),
                authority.clone(),
            )
            .into(),
        ];
        let mut chain = CertifiedTestChain::start(config).unwrap();
        let bootstrap = iroha_data_model::privacy::PrivacyOrchardPoolBootstrapV1::new(
            PrivacyPoolIdV1::new(POOL),
            asset("cash"),
            AssetBalanceScope::Global,
            reserve.clone(),
        )
        .unwrap();
        let tx = chain.sign(
            &signer,
            [BootstrapPrivacyOrchardPoolV1::new(bootstrap).into()],
            1_001,
        );
        assert_eq!(chain.commit(vec![tx]), vec![true]);
        assert_eq!(chain.height(), 2);
        (
            chain,
            reserve.to_i105_for_discriminant(PREFIX).unwrap(),
            authority.to_i105_for_discriminant(PREFIX).unwrap(),
        )
    }

    fn selected_schema(chain: &CertifiedTestChain) -> PyStateProofSchema {
        let view = chain.state().view();
        let selection = view.world().runtime_selection();
        let definitions = &iroha_core::runtime::release_catalog().unwrap().definitions;
        let bundle = norito::encode_canonical(&(
            selection.clone(),
            selection
                .installed_storage
                .iter()
                .map(|id| definitions[id].clone())
                .collect::<Vec<_>>(),
        ))
        .unwrap();
        let digest = iroha_core::runtime::keyed_state::schema_digest(selection).unwrap();
        assert!(SelectedStateSchemaV1::from_bundle(&bundle, [0; 32]).is_err());
        PyStateProofSchema(SelectedStateSchemaV1::from_bundle(&bundle, digest).unwrap())
    }

    #[test]
    fn certified_bootstrap_survives_tip_advance_and_rejects_replay() {
        Python::initialize();
        for extended in [false, true] {
            let (mut chain, reserve, other) = certified_pool(extended);
            let checkpoint = build_checkpoint(&chain.state().view(), 2).unwrap();
            let checkpoint_hex = hex::encode(checkpoint.encode_canonical().unwrap());
            let network = hex::encode(chain.network_id().as_bytes());
            let schema = selected_schema(&chain);
            let pool = hex::encode(POOL);
            let cash = asset("cash").to_string();
            let budget = iroha_allocation::AllocationBudget::new(64 * 1024 * 1024);
            let fetch = |chain: &CertifiedTestChain, reserve: &str| {
                let keys = request_keys(&pool, &cash, reserve);
                let tip = chain.committed(chain.height());
                let rows = chain
                    .state()
                    .keyed_state_rows(chain.state().view(), &tip, &keys, &budget)
                    .unwrap();
                norito::encode_canonical(&*rows).unwrap()
            };
            let original = fetch(&chain, &reserve);
            chain.commit(Vec::new());
            let latest = fetch(&chain, &reserve);
            let absent_custody = fetch(&chain, &other);
            let frames = (2..=3)
                .map(|h| {
                    hex::encode(
                        norito::encode_canonical(&build_proof(&chain.state().view(), h).unwrap())
                            .unwrap(),
                    )
                })
                .collect::<Vec<_>>();
            let verify = |wire: &[u8],
                          page: &[String],
                          net: &str,
                          height,
                          admission,
                          p: &str,
                          a: &str,
                          r: &str| {
                Python::attach(|py| {
                    verify_orchard_bootstrap_rows_v1_py(
                        py,
                        wire,
                        &schema,
                        &checkpoint_hex,
                        page.to_vec(),
                        net,
                        height,
                        admission,
                        PREFIX,
                        p,
                        a,
                        r,
                    )
                })
            };
            for (height, proof) in [(2, &original), (3, &latest)] {
                let page = &frames[..height as usize - 1];
                let output =
                    verify(proof, page, &network, height, 2, &pool, &cash, &reserve).unwrap();
                let summary: Value = norito::json::from_str(&output).unwrap();
                let expected = OrchardBootstrap::selected(PREFIX, &pool, &cash, &reserve)
                    .unwrap()
                    .state;
                let rows: KeyedStateRowsV1 = norito::decode_canonical(proof).unwrap();
                assert_eq!(
                    summary,
                    norito::json!({
                        "network_id_hex": (network.clone()), "height": height, "admission_height": 2u64,
                        "chain_discriminant": PREFIX, "pool_id_hex": (pool.clone()),
                        "asset_definition_id": (cash.clone()), "reserve_account": (reserve.clone()),
                        "bootstrap_digest_hex": (hex::encode(expected.bootstrap_digest().as_bytes())),
                        "root_hex": (hex::encode(iroha_core_privacy::privacy_engines::orchard::orchard_empty_root_v1())),
                        "epoch": 1u64, "leaf_count": 0u64, "public_balance_scope": "Global",
                        "schema_hash_hex": (hex::encode(schema.0.digest())), "block_hash_hex": (hex::encode(rows.block_hash.as_ref()))
                    })
                );
            }
            let at_tip =
                |wire: &[u8]| verify(wire, &frames, &network, 3, 2, &pool, &cash, &reserve);
            assert!(at_tip(&original).is_err());
            assert!(
                verify(
                    &latest,
                    &frames[..1],
                    &network,
                    3,
                    2,
                    &pool,
                    &cash,
                    &reserve
                )
                .is_err()
            );
            assert!(
                verify(
                    &latest,
                    &frames,
                    &"ff".repeat(32),
                    3,
                    2,
                    &pool,
                    &cash,
                    &reserve
                )
                .is_err()
            );
            assert!(verify(&latest, &frames, &network, 3, 3, &pool, &cash, &reserve).is_err());
            assert!(
                verify(
                    &latest,
                    &frames,
                    &network,
                    3,
                    2,
                    &"cd".repeat(32),
                    &cash,
                    &reserve
                )
                .is_err()
            );
            assert!(
                verify(
                    &latest,
                    &frames,
                    &network,
                    3,
                    2,
                    &pool,
                    &asset("other").to_string(),
                    &reserve
                )
                .is_err()
            );
            assert!(verify(&latest, &frames, &network, 3, 2, &pool, &cash, &other).is_err());
            assert!(
                verify(
                    &absent_custody,
                    &frames,
                    &network,
                    3,
                    2,
                    &pool,
                    &cash,
                    &other
                )
                .is_err()
            );
            let mut altered: KeyedStateRowsV1 = norito::decode_canonical(&latest).unwrap();
            altered.rows[0].value.as_mut().unwrap()[0] ^= 1;
            assert!(at_tip(&norito::encode_canonical(&altered).unwrap()).is_err());
            let mut incomplete: KeyedStateRowsV1 = norito::decode_canonical(&latest).unwrap();
            incomplete.rows.pop();
            assert!(at_tip(&norito::encode_canonical(&incomplete).unwrap()).is_err());
        }
    }
}
