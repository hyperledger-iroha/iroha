//! Reproduce the signed economic read frames shared by the Torii SDK tests.
//!
//! Each `reads` row is the exact response body of one route for one signer.
//! Each `foreign` row differs from it in one identity: the network, the facility
//! or other subject, the case, or the account. A reader must refuse those rows.
//! `--check` compares the retained fixture with this encoder and writes nothing.
use std::{fs, io, path::Path};

use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    account::{AccountId, address::ChainDiscriminantGuard},
    block::BlockHeader,
    governance::economics::{
        FinalityV1, Id, RefusalV1, StageV1, frame,
        guidance::SettlementRiskV1,
        reads::{
            ExternalClaimV1, ExternalDispositionV1, FacilityReadV1, MandateReadV1, OrderReadV1,
            OrderStatusV1, OwnParticipationReadV1, ParticipationReadV1, PetitionReadV1,
            ReceiptReadV1,
        },
    },
    id::NetworkId,
};
use norito::{json, json::Value};

const HEIGHT: u64 = 0x0102_0304_0506_0708;
const DISCRIMINANT: u16 = 753;
const FIXTURE: &str = "../../fixtures/governance/economic_reads_v1.json";
const RECORDS: &str = "iroha_data_model::governance::economics::reads";

/// The identities one response must repeat from its request.
#[derive(Clone)]
struct Request {
    network: NetworkId,
    id: Id,
    case: Id,
    account: AccountId,
}

fn encode<T: norito::NoritoSerialize>(value: &T) -> io::Result<String> {
    frame(value)
        .map(hex::encode)
        .map_err(|error| io::Error::other(format!("invalid economic read {error:?}")))
}

fn network(seed: u8) -> NetworkId {
    let hash = Hash::prehashed([seed; Hash::LENGTH]);
    NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(hash))
}

fn account(seed: u8) -> AccountId {
    let key = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
    AccountId::new(key.public_key().clone())
}

fn order_status(order: Id) -> OrderStatusV1 {
    let mut external = [None; 16];
    external[0] = Some(ExternalClaimV1 {
        deadline: HEIGHT - 1,
        residual_risk: SettlementRiskV1::Foreign,
        local_consent: true,
        foreign_consent: Some(true),
        common_consent: true,
        backed: true,
        finality: Some(FinalityV1::Covered),
        contested: false,
        disposition: ExternalDispositionV1::Released,
    });
    OrderStatusV1 {
        facility: [1; 32],
        mandate: [2; 32],
        order,
        revision: 9,
        stage: StageV1::Current,
        due: HEIGHT,
        arrears: 0,
        outstanding: 800,
        undrawn: 0,
        lost: 0,
        recovered: 0,
        fees_paid: 0,
        fee_waived: 0,
        protection: 200,
        junior_open: 0,
        junior_undrawn: 0,
        junior_lost: 0,
        junior_recovered: 0,
        unresolved_external_claims: 0,
        pending_settlements: 0,
        covered_settlements: 2,
        expired_settlements: 0,
        compensated_settlements: 0,
        contested_claims: 0,
        external,
    }
}

/// The seven responses, as `(route name, record, path below the base, frame)`.
fn responses(request: Request) -> io::Result<[(&'static str, &'static str, String, String); 7]> {
    let Request {
        network,
        id,
        case,
        account,
    } = request;
    let (height, name, case_name) = (HEIGHT, hex::encode(id), hex::encode(case));
    let facility = format!("facilities/{name}");
    Ok([
        (
            "facility",
            "FacilityReadV1",
            facility.clone(),
            encode(&FacilityReadV1 {
                network,
                height,
                facility: id,
                account: account.clone(),
                head: None,
                claimable: 0,
            })?,
        ),
        (
            "mandate",
            "MandateReadV1",
            format!("mandates/{name}"),
            encode(&MandateReadV1 {
                network,
                height,
                mandate: id,
                summary: None,
            })?,
        ),
        (
            "order",
            "OrderReadV1",
            format!("orders/{name}"),
            encode(&OrderReadV1 {
                network,
                height,
                order: id,
                status: Some(order_status(id)),
            })?,
        ),
        (
            "receipt",
            "ReceiptReadV1",
            format!("receipts/{name}"),
            encode(&ReceiptReadV1 {
                network,
                height,
                operation: id,
                receipt: None,
            })?,
        ),
        (
            "petition",
            "PetitionReadV1",
            format!("{facility}/petitions/{case_name}"),
            encode(&PetitionReadV1 {
                network,
                height,
                facility: id,
                case,
                docket: None,
            })?,
        ),
        (
            "participation",
            "ParticipationReadV1",
            format!("{facility}/participation"),
            encode(&ParticipationReadV1 {
                network,
                height,
                facility: id,
                report: None,
                refusal: Some(RefusalV1::Closed),
            })?,
        ),
        (
            "own_participation",
            "OwnParticipationReadV1",
            format!("{facility}/participation/me"),
            encode(&OwnParticipationReadV1 {
                network,
                height,
                facility: id,
                account,
                assignment: None,
            })?,
        ),
    ])
}

fn fixture() -> io::Result<String> {
    let _discriminant = ChainDiscriminantGuard::enter(DISCRIMINANT);
    // High bytes expose signed-byte comparisons. Distinct bytes expose reordering.
    let id: Id = std::array::from_fn(|i| 0x7F_u8.wrapping_add(u8::try_from(i).unwrap_or(0)));
    let request = Request {
        network: network(0xA5),
        id,
        case: [0xCD; 32],
        account: account(7),
    };
    let mut last_byte = id;
    last_byte[31] ^= 1;
    let changes = [
        (
            "network",
            Request {
                network: network(0xA7),
                ..request.clone()
            },
        ),
        (
            "subject",
            Request {
                id: last_byte,
                ..request.clone()
            },
        ),
        (
            "case",
            Request {
                case: [0xCE; 32],
                ..request.clone()
            },
        ),
        (
            "account",
            Request {
                account: account(8),
                ..request.clone()
            },
        ),
    ];
    let expected = responses(request.clone())?;
    let reads = expected
        .iter()
        .map(|(name, record, path, frame)| {
            json!({
                "name": (*name),
                "path": (format!("/v1/gov/economics/{path}")),
                "record": (format!("{RECORDS}::{record}")),
                "frame_hex": (frame.as_str()),
            })
        })
        .collect::<Vec<_>>();
    let mut foreign = Vec::new();
    for (identity, change) in changes {
        for (row, right) in responses(change)?.iter().zip(&expected) {
            // Only the petition names a case. The facility and own views bind the signer.
            if row.3 != right.3 {
                foreign.push(json!({
                    "name": (row.0),
                    "identity": identity,
                    "frame_hex": (row.3.as_str()),
                }));
            }
        }
    }
    let document = json!({
        "schema": "iroha.governance.economic_reads.v1",
        "network_id": (request.network.to_string()),
        "account_id": (request.account.to_string()),
        "chain_discriminant": DISCRIMINANT,
        "height": (HEIGHT.to_string()),
        "id": (hex::encode(id)),
        "case_id": (hex::encode(request.case)),
        "reads": (Value::Array(reads)),
        "foreign": (Value::Array(foreign)),
    });
    let mut text = json::to_json_pretty(&document).map_err(io::Error::other)?;
    text.push('\n');
    Ok(text)
}

fn main() -> io::Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(FIXTURE);
    let text = fixture()?;
    match std::env::args().nth(1).as_deref() {
        None => fs::write(path, text),
        Some("--check") if fs::read_to_string(&path)? == text => Ok(()),
        Some("--check") => Err(io::Error::other("the economic read fixture is stale")),
        Some(_) => Err(io::Error::other("expected no argument or --check")),
    }
}
