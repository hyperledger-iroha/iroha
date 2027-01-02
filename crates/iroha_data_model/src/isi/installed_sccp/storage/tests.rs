//! Exact source and successor bytes, including rejection of successor-only profiles.

use super::*;
use crate::sccp::{
    deployment::{
        SccpCommitteePinV1, SccpDeploymentV1, SccpEvmDeploymentV1, SccpSolanaDeploymentV1,
        SccpTonCodeRefV1, SccpTonDeploymentV1,
    },
    fast_pause::{SccpFastPauseEndorsementV1, SccpPassPositionV1},
    inbound::{SccpInboundStatusV1, SccpPendingReasonV1, SccpSourceLocatorV1},
    light_client::{
        SccpLcCheckpointDataV1, SccpLcCheckpointOriginV1, SccpLcHeadV1, SccpLcPointV1,
        SccpLightClientParamsV1,
    },
    outbound::SccpOutboundStatusV1,
    registry::SccpRouteRevisionV1,
};
use iroha_crypto::{Hash, HashOf};
use std::collections::BTreeSet;

fn encode<T: codec::Encode>(value: &T) -> Result<Vec<u8>, norito::Error> {
    codec::encode_bare_with_layout(value, WireLayout::Compact)
}

fn root(seed: u8) -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::<crate::block::BlockHeader>::from_untyped_unchecked(
        Hash::new([seed; Hash::LENGTH]),
    ))
}

fn table(namespace: &str) -> &'static Table {
    TABLES
        .iter()
        .find(|entry| entry.namespace() == namespace)
        .unwrap()
}

fn round(id: &NetworkId) -> SccpFastPauseRoundV1 {
    let escrow = sccp_network_escrow_account_id_v1(id, Expanded::TonTestnet).unwrap();
    SccpFastPauseRoundV1 {
        panel_id: [1; 32],
        panel_seq: 1,
        head: 6,
        opened_at_ms: 10,
        closes_at_ms: 20,
        endorsers: [(
            escrow,
            SccpFastPauseEndorsementV1 {
                incident_digest: [4; 32],
                recorded_at_height: 3,
            },
        )]
        .into(),
        certify_due: false,
    }
}

fn client() -> SccpLightClientV1 {
    SccpLightClientV1 {
        params: SccpLightClientParamsV1::defaults_for(Expanded::TonTestnet).unwrap(),
        head: SccpLcHeadV1 {
            latest_set_id: 4,
            latest_finalized: SccpLcPointV1 {
                source_height: 23,
                block_hash: [3; 32],
                source_time_ms: 100,
            },
            last_progress_taira_ms: 101,
        },
        frozen: None,
        state_hash: [6; 32],
    }
}

#[test]
fn every_projected_row_preserves_both_leaves_and_rejects_trailing_bytes() {
    let id = root(1);
    let n = Expanded::TonTestnet;
    let escrow = sccp_network_escrow_account_id_v1(&id, n).unwrap();
    let mut seen = BTreeSet::new();
    macro_rules! row {
        ($name:literal, $key:expr, $value:expr $(,)?) => {{
            let table = table(concat!("world.sccp_", $name));
            assert!(seen.insert(table.namespace()));
            let mut key = encode(&$key).unwrap();
            let mut value = encode(&$value).unwrap();
            assert_eq!(
                table.project(&id, &key, &value).unwrap(),
                (key.as_slice(), value.as_slice())
            );
            key.push(0);
            assert!(matches!(
                table.project(&id, &key, &value),
                Err(MigrationError::Source(_))
            ));
            key.pop();
            value.push(0);
            assert!(matches!(
                table.project(&id, &key, &value),
                Err(MigrationError::Source(_))
            ));
        }};
    }

    row!(
        "block_leaves",
        (23_u64, 1_u32),
        SccpLeafRefV1::control(n, 1, 2)
    );
    row!(
        "control_messages",
        (n, 1_u32, 2_u64),
        SccpControlRecordV1 {
            track: 1,
            parliament_paused: true,
            fast_pause_until_ms: 0,
            certificate_id: [1; 32],
            effect_hash: [2; 32],
            height: 23,
            commitment_index: 1,
            leaf: [4; 32],
        }
    );
    row!("destination_words", [4_u8; 32], (n, 1_u32));
    row!(
        "fast_pause_rounds",
        (n, SccpPanelRoleV1::Backup),
        round(&id)
    );
    row!("fast_pause_suspended_until_ms", n, 13_u64);
    row!(
        "fast_pauses",
        n,
        SccpFastPauseV1 {
            certificate_id: [1; 32],
            effect_hash: [2; 32],
            panel_id: [3; 32],
            enacted_at: SccpPassPositionV1 {
                height: 6,
                position: 3
            },
            enacted_at_ms: 50,
            until_ms: 90,
            taira: true,
            revisions: vec![1],
        }
    );
    row!(
        "governance_revisions",
        SccpGovernanceSubjectV1::FastHold(n),
        6_u64
    );
    row!(
        "inbound_messages",
        [2_u8; 32],
        SccpInboundRecordV1 {
            network: n,
            revision: 1,
            payload: vec![1, 3],
            source_locator: SccpSourceLocatorV1 {
                source_height: 17,
                block_hash: [9; 32],
                index_in_block: 1,
            },
            proven_at_height: 20,
            fee_due: 9,
            status: SccpInboundStatusV1::pending(SccpPendingReasonV1::Held),
        }
    );
    row!(
        "light_client_checkpoints",
        (n, 23_u64),
        SccpLcCheckpointV1 {
            data: SccpLcCheckpointDataV1 {
                source_height: 23,
                block_hash: [3; 32],
                state_root: None,
                receipts_or_tx_root: [6; 32],
                source_time_ms: 100,
            },
            recorded_at_taira_ms: 101,
            origin: SccpLcCheckpointOriginV1::Advance,
        }
    );
    row!(
        "light_client_profiles",
        (n, 2_u32),
        SccpLcProfileActivationV1 {
            profile_hash: [7; 32],
            activation_height: 9,
            proposal_id: [3; 32],
        }
    );
    row!(
        "light_client_sets",
        (n, 4_u64),
        SccpLcConsensusSetV1 {
            set_id: 4,
            valid_from_source_height: 22,
            superseded_at_source_ms: None,
            set_bytes: vec![1, 2, 3],
        }
    );
    row!("light_client_stride_index", (n, 23_u64), 9_u64);
    row!("light_clients", n, client());
    row!("outbound_by_nonce", (n, 1_u32, 0_u64), [8_u8; 32]);
    row!(
        "outbound_messages",
        [8_u8; 32],
        SccpOutboundMessageRecordV1 {
            network: n,
            revision: 1,
            nonce: 0,
            height: 22,
            commitment_index: 0,
            deadline_ms: 900,
            sender: escrow.clone(),
            amount: 41,
            payload: vec![9, 0, 4],
            leaf: [1; 32],
            status: SccpOutboundStatusV1::Recorded,
        }
    );
    row!("pending_counts", (n, 1_u32), (5_u64, 8_u64));
    row!("pending_refund_amount", (n, 1_u32), u128::MAX);
    row!("reconciliation_proven", (n, 1_u32, [1_u8; 32]), 19_u128);
    row!(
        "reconciliations",
        (n, 1_u32),
        SccpReconciliationStateV1 {
            opened_at_ms: 60,
            closes_at_ms: 90,
            forged_supply: 19,
            rho: None,
            settled_face: 0,
        }
    );
    let mut route = SccpRouteV1::empty(n, escrow).unwrap();
    route.stranded = 23;
    row!("routes", n, route);
    assert_eq!(seen.len(), TABLES.len());
}

#[test]
fn bare_layout_is_fixed_and_both_decoders_must_accept_the_row() {
    let id = root(8);
    let key = (Expanded::TonTestnet, 1_u32);
    let value = 41_u128;
    let refunds = table("world.sccp_pending_refund_amount");
    for rejected in [
        norito::encode_canonical(&key).unwrap(),
        codec::encode_bare_with_layout(&key, WireLayout::Dense).unwrap(),
        codec::encode_bare_with_layout(&key, WireLayout::Fixed).unwrap(),
    ] {
        assert!(matches!(
            refunds.project(&id, &rejected, &encode(&value).unwrap()),
            Err(MigrationError::Source(_))
        ));
    }
    let incompatible = table!("test", u32 => u64, u32);
    assert!(matches!(
        incompatible.project(&id, &encode(&2_u32).unwrap(), &encode(&1_u32).unwrap()),
        Err(MigrationError::Target(_))
    ));
}

#[test]
fn source_rejects_expanded_route_even_inside_keys_and_values() {
    for new in [
        Expanded::TonTestnetKusd,
        Expanded::SolanaTestnet,
        Expanded::EthereumSepolia,
    ] {
        source_rejects(new);
    }
}

fn source_rejects(new: Expanded) {
    let id = root(2);
    let escrow = sccp_network_escrow_account_id_v1(&id, new).unwrap();
    macro_rules! refuse {
        ($name:literal, $key:expr, $value:expr) => {
            assert!(matches!(
                table(concat!("world.sccp_", $name)).project(
                    &id,
                    &encode(&$key).unwrap(),
                    &encode(&$value).unwrap()
                ),
                Err(MigrationError::Source(_))
            ));
        };
    }
    refuse!("routes", new, SccpRouteV1::empty(new, escrow).unwrap());
    refuse!(
        "fast_pause_rounds",
        (new, SccpPanelRoleV1::Primary),
        round(&id)
    );
    refuse!(
        "governance_revisions",
        SccpGovernanceSubjectV1::Route(new),
        1_u64
    );
    refuse!("reconciliation_proven", (new, 1_u32, [0_u8; 32]), 3_u128);
    refuse!("destination_words", [4_u8; 32], (new, 1_u32));
    refuse!(
        "block_leaves",
        (1_u64, 1_u32),
        SccpLeafRefV1::control(new, 1, 1)
    );
    let mut invalid = client();
    invalid.params.network = new;
    refuse!("light_clients", Expanded::TonTestnet, invalid);
}

/// A retained route keeps its deployments, and none of them can be a Solana bridge.
#[test]
fn route_revisions_keep_the_two_installed_deployment_families() {
    let id = root(6);
    let network = Expanded::TonTestnet;
    let key = encode(&network).unwrap();
    let escrow = sccp_network_escrow_account_id_v1(&id, network).unwrap();
    let code = SccpTonCodeRefV1 {
        hash: [3; 32],
        depth: 2,
    };
    for (deployment, retained) in [
        (
            SccpDeploymentV1::Evm(SccpEvmDeploymentV1 {
                address: [1; 20],
                runtime_code_hash: [2; 32],
            }),
            true,
        ),
        (
            SccpDeploymentV1::Ton(SccpTonDeploymentV1 {
                master_account: [1; 32],
                minter_code: code,
                wallet_code: code,
                bucket_code: code,
            }),
            true,
        ),
        (
            SccpDeploymentV1::Solana(SccpSolanaDeploymentV1 {
                program: [1; 32],
                program_hash: [2; 32],
                bridge: [3; 32],
            }),
            false,
        ),
    ] {
        let mut route = SccpRouteV1::empty(network, escrow.clone()).unwrap();
        let committee = SccpCommitteePinV1 {
            generation: 1,
            committee_root: [4; 32],
            start_height: 5,
            until_ms: 6,
        };
        let revision = SccpRouteRevisionV1::staged(1, deployment, committee, 7, 8);
        route.revisions.insert(1, revision);
        let value = encode(&route).unwrap();
        let projected = table("world.sccp_routes").project(&id, &key, &value);
        if retained {
            projected.unwrap();
        } else {
            assert!(matches!(projected, Err(MigrationError::Source(_))));
        }
    }
}

#[test]
fn route_and_light_client_bindings_survive_the_projection() {
    let id = root(4);
    let key = encode(&Expanded::TonTestnet).unwrap();
    let other = encode(&Expanded::TonMainnet).unwrap();
    let routes = table("world.sccp_routes");
    let escrow = sccp_network_escrow_account_id_v1(&id, Expanded::TonTestnet).unwrap();
    let mut route = SccpRouteV1::empty(Expanded::TonTestnet, escrow).unwrap();
    let value = encode(&route).unwrap();
    assert!(matches!(
        routes.project(&root(5), &key, &value),
        Err(MigrationError::RouteMismatch)
    ));
    assert!(matches!(
        routes.project(&id, &other, &value),
        Err(MigrationError::RouteMismatch)
    ));
    route.route_id.push_str("_kusd");
    assert!(matches!(
        routes.project(&id, &key, &encode(&route).unwrap()),
        Err(MigrationError::RouteMismatch)
    ));

    let clients = table("world.sccp_light_clients");
    let mut value = client();
    assert!(matches!(
        clients.project(&id, &other, &encode(&value).unwrap()),
        Err(MigrationError::LightClientMismatch)
    ));
    value.params.checkpoint_stride = 1;
    assert!(matches!(
        clients.project(&id, &key, &encode(&value).unwrap()),
        Err(MigrationError::LightClientMismatch)
    ));
}
