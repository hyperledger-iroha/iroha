//! Reproduce the signed economic read frames shared by the Torii SDK tests.
//!
//! Each `reads` row is the exact response body of one route for one signer.
//! The routes use the same lookup bytes in independent namespaces. The order
//! names its own originating mandate, distinct from the mandate lookup below.
//! The lookup bytes deliberately span the signed-byte boundary. For the order
//! route this synthetic identifier stands in for a producer-derived order ID.
//! Each `foreign` row differs from it in one identity: the network, the facility
//! or other subject, the case, or the account. A reader must refuse those rows.
//! `--check` compares the retained fixture with this encoder and writes nothing.
use std::{fs, io, path::Path};

use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    account::{AccountId, address::ChainDiscriminantGuard},
    asset::AssetDefinitionId,
    block::BlockHeader,
    governance::economics::{
        CurrencyV1, FinalityV1, FundingV1, Id, RefusalV1, StageV1, TotalsV1, frame,
        guidance::{
            SettlementActionV1, SettlementChangeV1, SettlementEventV1, SettlementKindV1,
            SettlementRiskV1, SettlementSourceV1, SettlementTermsV1, SettlementV1,
        },
        reads::{
            ApplicationOutcomesV1, ClearingOutcomesV1, ExternalClaimV1, ExternalDispositionV1,
            FacilityReadV1, MandateReadV1, MandateSummaryV1, OrderReadV1, OrderStatusV1,
            OwnParticipationReadV1, ParticipationReadV1, PetitionReadV1, ReceiptReadV1,
        },
    },
    id::NetworkId,
};
use iroha_model_base::domain::DomainId;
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

// At exclusive expiry one positive award was filed, one went unused and one
// application received no award. The live loan has 200 of locked protection.
fn mandate_read(network: NetworkId, mandate: Id) -> io::Result<MandateReadV1> {
    let summary = MandateSummaryV1 {
        mandate,
        facility: [1; 32],
        sequence: 1,
        predecessor: None,
        funding: FundingV1::Subscribed,
        currency: CurrencyV1 {
            asset: AssetDefinitionId::derive_from_components(
                DomainId::try_new("island", "universal").map_err(io::Error::other)?,
                "shell".parse().map_err(io::Error::other)?,
            ),
            scale: 0,
        },
        totals: TotalsV1 {
            released: 800,
            outstanding: 800,
            at_risk: 600,
            custody: 200,
            ..TotalsV1::default()
        },
        outcomes: ApplicationOutcomesV1 {
            filed: 1,
            live: 1,
            ..ApplicationOutcomesV1::default()
        },
        clearing: Some(ClearingOutcomesV1 {
            sealed_at: HEIGHT - 20,
            expires_at: HEIGHT,
            zero_fill: 1,
            positive: 2,
        }),
    };
    MandateReadV1::project(network, HEIGHT, mandate, Some(summary))
        .map_err(|error| io::Error::other(format!("invalid mandate fixture {error:?}")))
}

fn order_status(order: Id) -> Result<OrderStatusV1, RefusalV1> {
    // By HEIGHT - 5 the plant has applied, received two quotes, chosen a
    // provider, obtained five approvals, subscribed, reserved and started.
    // There is no upfront payment. The import and domestic draw share a
    // release window from HEIGHT - 3 through HEIGHT - 2.
    let started = 12;
    let draws = [500, 300];
    let foreign = [8; 32];
    let terms = SettlementTermsV1 {
        mandate: [2; 32],
        order,
        claim: [3; 32],
        deadline: HEIGHT - 2,
        currency: [9; 32],
        custodian: [4; 32],
        reviewer: [12; 32],
        review_at: HEIGHT - 1,
        inspector: [5; 32],
        local: [6; 32],
        common: [7; 32],
        foreign: Some(foreign),
        residual_risk: SettlementRiskV1::Foreign,
        kind: SettlementKindV1::Import {
            invoice: draws[0],
            substitution: 0,
            local_due: 0,
            local_currency: [10; 32],
        },
    };
    let mut book = SettlementV1::new(terms)?;
    let consent = terms.consent()?;
    let pledge = SettlementChangeV1::Pledge {
        title: [11; 32],
        owner: terms.local,
        currency: terms.currency,
        amount: draws[0],
        source: SettlementSourceV1::Final,
    };
    let findings = [
        (terms.local, consent),
        (terms.common, consent),
        (foreign, consent),
        (terms.custodian, pledge),
        (terms.custodian, SettlementChangeV1::Finalize),
    ];
    for (index, (actor, change)) in (0_u8..).zip(findings) {
        book.apply(SettlementEventV1 {
            operation: [20 + index; 32],
            actor,
            height: HEIGHT - 4,
            action: SettlementActionV1 {
                evidence: [30 + index; 32],
                available_at: HEIGHT - 4,
                expires_at: HEIGHT,
                change,
            },
        })?;
    }
    let view = book.view()?;
    // Inspect, Reconcile(Covered), Release for each of the two draws.
    let covered_settlements = draws.len() as u64;
    let mut external = [None; 16];
    external[0] = Some(ExternalClaimV1 {
        deadline: terms.deadline,
        residual_risk: terms.residual_risk,
        local_consent: view.local,
        foreign_consent: view.foreign,
        common_consent: view.common,
        backed: book.backed(),
        finality: Some(FinalityV1::Covered),
        contested: false,
        disposition: ExternalDispositionV1::Released,
    });
    Ok(OrderStatusV1 {
        facility: [1; 32],
        mandate: terms.mandate,
        order,
        revision: started + findings.len() as u64 + 3 * covered_settlements,
        stage: StageV1::Commissioning,
        due: HEIGHT,
        arrears: 0,
        outstanding: draws.into_iter().sum(),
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
        covered_settlements,
        expired_settlements: 0,
        compensated_settlements: 0,
        contested_claims: 0,
        external,
    })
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
    let order = order_status(id)
        .and_then(|status| OrderReadV1::project(network, height, id, Some(status)))
        .map_err(|error| io::Error::other(format!("invalid plant fixture {error:?}")))?;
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
            encode(&mandate_read(network, id)?)?,
        ),
        (
            "order",
            "OrderReadV1",
            format!("orders/{name}"),
            encode(&order)?,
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

#[test]
fn sealed_intake_and_pending_commissioning_survive_the_shared_frames() -> io::Result<()> {
    use iroha_data_model::governance::economics::read_frame;

    let _discriminant = ChainDiscriminantGuard::enter(DISCRIMINANT);
    let id = [0x7F; 32];
    let rows = responses(Request {
        network: network(0xA5),
        id,
        case: [0xCD; 32],
        account: account(7),
    })?;
    let bytes =
        |name: &str| hex::decode(&rows.iter().find(|row| row.0 == name).unwrap().3).unwrap();
    let mut mandate = read_frame::<MandateReadV1>(&bytes("mandate")).unwrap();
    assert_eq!(mandate.mandate, id);
    let summary = mandate.summary.as_ref().unwrap();
    let clearing = summary.clearing.unwrap();
    assert_eq!(
        (
            clearing.zero_fill,
            clearing.positive,
            summary.outcomes.filed
        ),
        (1, 2, 1)
    );
    assert_eq!(clearing.expires_at, mandate.height);
    assert_eq!(mandate.unfiled_at_expiry(), Some(1));
    mandate.height -= 1;
    assert_eq!(mandate.unfiled_at_expiry(), None);
    let order = read_frame::<OrderReadV1>(&bytes("order")).unwrap();
    let status = order.status.unwrap();
    assert_eq!(status.order, id);
    assert_eq!(status.stage, StageV1::Commissioning);
    assert_eq!(status.due, order.height);
    assert_eq!((status.revision, status.covered_settlements), (23, 2));
    let import = status.external[0].unwrap();
    assert_eq!(import.deadline.checked_add(2), Some(status.due));
    assert_eq!(import.disposition, ExternalDispositionV1::Released);
    assert!(import.accepted() && import.backed);
    assert_eq!(
        (status.undrawn, status.outstanding, status.arrears),
        (0, 800, 0)
    );
    Ok(())
}
