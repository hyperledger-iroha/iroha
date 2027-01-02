//! What a claim and a refund say about an advance, and which retained transactions count as one.

use super::*;
use clap::Parser as _;
use iroha_data_model::{
    account::AccountId,
    sccp::{escrow::sccp_taira_kusd_asset_definition_id, light_client::SccpLightClientParamsV1},
    transaction::{FeeChargeKind, FeePaymentIntent, TransactionBuilder},
};
use iroha_sccp::{
    light_client::{
        ethereum::EthereumHeaderSegmentV1,
        proof::{SccpLcAdvanceV1, SccpLcSegmentV1},
    },
    test_support::ethereum::SyntheticBeaconChainV1,
};
use iroha_torii_shared::{FeeQuoteComponent, FeeQuoteObservation};
use iroha_version::codec::DecodeVersioned as _;

#[derive(clap::Parser)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

/// `command` from a saved cut.
fn parsed(command: &[&str], more: &[&str]) -> std::result::Result<Command, clap::Error> {
    let public = key().public_key().to_string();
    let hash = iroha_crypto::Hash::new(b"selected original").to_string();
    let mut args = vec!["sccp"];
    args.extend(command);
    args.extend(["--signed-genesis", "genesis.nrt"]);
    args.extend(["--genesis-manifest", "genesis.json"]);
    args.extend(["--genesis-public-key", &public]);
    args.extend(["--genesis-hash", &hash]);
    args.extend(["--at-height", "2", "--world-snapshot", "world.nrt"]);
    args.extend(["--world-schema-hash", &hash]);
    args.extend(more);
    Cli::try_parse_from(args).map(|cli| cli.command)
}

fn claim(network: &str, more: &[&str]) -> std::result::Result<ClaimArgs, clap::Error> {
    let command = ["claim", "--network", network, "--tx-hash", "00"];
    parsed(&command, more).map(|command| match command {
        Command::Claim(args) => args,
        _ => unreachable!("only claims are parsed here"),
    })
}

fn refund(more: &[&str]) -> transfers::RefundArgs {
    let command = ["refund", "--message-id", "00", "--tx-hash", "00"];
    match parsed(&command, more).unwrap() {
        Command::Refund(args) => args,
        _ => unreachable!("only refunds are parsed here"),
    }
}

fn key() -> iroha_crypto::KeyPair {
    iroha_crypto::KeyPair::from_seed(vec![7; 32], iroha_crypto::Algorithm::Ed25519)
}

fn advance(network: SccpNetworkV1, frame: &SccpLcAdvanceV1) -> AdvanceSccpLightClientV1 {
    AdvanceSccpLightClientV1 {
        network,
        expected_state_hash: None,
        advance: frame.to_bytes().unwrap(),
    }
}

/// An advance of Ethereum from one sync-committee period to the next.
fn period(from: u64) -> AdvanceSccpLightClientV1 {
    advance(
        SccpNetworkV1::EthereumMainnet,
        &SyntheticBeaconChainV1::mainnet().catch_up_advance(from, from + 1),
    )
}

/// A quote with at most `amounts`, in the asset and the number that each names.
fn quote(
    amounts: &[(iroha_data_model::asset::AssetDefinitionId, &str)],
) -> (AccountId, FeeQuoteResponse) {
    let payer = AccountId::new(key().public_key().clone());
    let quote = FeeQuoteResponse {
        intent: FeePaymentIntent::authority(Vec::new(), None),
        observation: FeeQuoteObservation {
            ledger_time_ms: 1,
            next_block_height: 7,
            route_dataspace_id: iroha_model_base::topology::DataSpaceId::UNIVERSAL,
        },
        components: amounts
            .iter()
            .map(|(asset, amount)| FeeQuoteComponent {
                kind: FeeChargeKind::Nexus,
                asset_definition_id: asset.clone(),
                max_amount: amount.parse().unwrap(),
            })
            .collect(),
        capacities: Vec::new(),
        decision: FeeQuoteDecision::Accepted {
            debit_source: FeeDebitSource::Account(payer.clone()),
            program_revision: None,
        },
    };
    (payer, quote)
}

#[test]
fn a_run_sends_at_most_one_advance_and_only_where_the_validators_are_slow() {
    for (network, pace) in [
        ("ton-mainnet", Some("one hour")),
        ("ton-testnet", Some("one hour")),
        ("ton-testnet-kusd", Some("one hour")),
        ("ethereum-mainnet", Some("3.5 days")),
        ("ethereum-sepolia", Some("3.5 days")),
        ("bsc-mainnet", None),
        ("solana-testnet", None),
    ] {
        let id = parse_network(network).unwrap();
        let named = keeper_pace(id);
        assert_eq!(named.is_some(), pace.is_some(), "{network}");
        assert!(
            pace.is_none_or(|pace| named.unwrap().contains(pace)),
            "{network}"
        );
        let plain = CatchUp::of(&claim(network, &[]).unwrap(), id);
        assert_eq!(plain.limit(), usize::from(pace.is_some()), "{network}");
        assert_eq!(CatchUp::alone(id), plain, "a refund from {network}");
        // The recipient's own bundle stays as it was.
        let bundle = claim(network, &["--self-claim", "--max-advances", "3"]).unwrap();
        assert_eq!(CatchUp::of(&bundle, id), CatchUp::Bundled(3), "{network}");
    }
    // The validators advance a light client of Ethereum after a quarter of its bound.
    for network in [
        SccpNetworkV1::EthereumMainnet,
        SccpNetworkV1::EthereumSepolia,
    ] {
        let params = SccpLightClientParamsV1::defaults_for(network).unwrap();
        assert_eq!(params.ws_bound_ms / 4, 7 * 12 * 60 * 60 * 1_000);
    }
}

#[test]
fn the_notice_names_the_step_the_payer_and_the_fee() {
    let xor = sccp_taira_xor_asset_definition_id();
    let (payer, free) = quote(&[]);
    let text = notice(Purpose::Claim, SccpNetworkV1::EthereumSepolia, &free);
    for part in [
        "cannot check the burn yet",
        "the newest validators of ethereum-sepolia.",
        "this run does not send the claim",
        &format!("your account {payer} nothing, even if it fails."),
        "The claim follows when you run the same command again with a newer cut",
        "--no-advance",
        "up to 3.5 days",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    // A refund says the same of its void.
    let text = notice(Purpose::Refund, SccpNetworkV1::EthereumSepolia, &free);
    for part in [
        "cannot check the void yet",
        "this run does not send the refund",
        "The refund follows when you run the same command again",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert!(!text.contains("burn") && !text.contains("claim"), "{text}");
    let (payer, paid) = quote(&[(xor.clone(), "0.25")]);
    let text = notice(Purpose::Claim, SccpNetworkV1::TonTestnetKusd, &paid);
    assert!(text.contains("validators of ton-testnet."), "{text}");
    assert!(
        text.contains(&format!("your account {payer} at most 0.25 XOR.")),
        "{text}"
    );
    assert!(!text.contains(&xor.to_string()), "{text}");
    // Only XOR has a name that the command can vouch for.
    let other = sccp_taira_kusd_asset_definition_id();
    let (_, both) = quote(&[(xor, "0.25"), (other.clone(), "2")]);
    let text = notice(Purpose::Claim, SccpNetworkV1::TonTestnet, &both);
    assert!(
        text.contains(&format!("at most 0.25 XOR and 2 {other}.")),
        "{text}"
    );
}

/// With an older cut the same advance is found again in the journal, and it is no claim.
#[test]
fn an_advance_that_an_earlier_run_has_finished_is_no_claim() {
    let ended = |outcome| SccpJournalOutcomeV1 {
        outcome,
        transaction: vec![1; 32],
        evidence: Vec::new(),
    };
    for purpose in [Purpose::Claim, Purpose::Refund] {
        for outcome in [
            SccpStepOutcomeKindV1::Confirmed,
            SccpStepOutcomeKindV1::Superseded,
        ] {
            let error = require_newest_cut(purpose, Some(&ended(outcome)))
                .unwrap_err()
                .to_string();
            let not_sent = format!("the {} was not sent", purpose.name());
            // The relayers start again with a newer cut when they read this.
            for part in [not_sent.as_str(), "export a newer cut"] {
                assert!(error.contains(part), "{part}: {error}");
            }
        }
        // The advance is on its way, or it failed and has said so.
        let failed = ended(SccpStepOutcomeKindV1::Failed);
        for outcome in [None, Some(&failed)] {
            assert!(require_newest_cut(purpose, outcome).is_ok());
        }
    }
}

#[test]
fn whoever_wants_no_advance_gets_the_command_and_the_time_instead() {
    for (network, chain, time) in [
        ("ton-testnet", "ton-testnet", "up to about one hour"),
        ("ton-testnet-kusd", "ton-testnet", "up to about one hour"),
        ("ethereum-sepolia", "ethereum-sepolia", "up to 3.5 days"),
    ] {
        let id = parse_network(network).unwrap();
        let args = claim(network, &["--no-advance"]).unwrap();
        // The claim finds out either way, or it could not say what is missing.
        assert_eq!(CatchUp::of(&args, id), CatchUp::Separate);
        let command = format!("`iroha sccp light-client advance --network {chain}`");
        for (purpose, no_advance, event, again) in [
            (
                Purpose::Claim,
                args.no_advance,
                "cannot check the burn yet",
                "run the claim again with a newer cut",
            ),
            (
                Purpose::Refund,
                refund(&["--no-advance"]).no_advance,
                "cannot check the void yet",
                "run the refund again with a newer cut",
            ),
        ] {
            let error = before(purpose, id, vec![period(1_868)], no_advance)
                .unwrap_err()
                .to_string();
            for part in ["Nothing was sent", command.as_str(), time, event, again] {
                assert!(error.contains(part), "{part}: {error}");
            }
        }
        // The command that it names exists and takes this network.
        let named = command.trim_matches('`');
        let words = named.split(' ').skip(1);
        assert!(Cli::try_parse_from(words).is_ok(), "{named}");
        assert_eq!(parse_source_chain(chain).unwrap(), id.source_chain());

        // An event in a stored epoch needs nothing, with or without the switch.
        assert!(!claim(network, &[]).unwrap().no_advance && !refund(&[]).no_advance);
        for purpose in [Purpose::Claim, Purpose::Refund] {
            assert_eq!(before(purpose, id, Vec::new(), true).unwrap(), None);
            let sent = before(purpose, id, vec![period(1_868)], false).unwrap();
            assert_eq!(sent, Some(period(1_868)));
        }
    }
    assert!(claim("ton-testnet", &["--no-advance", "--self-claim"]).is_err());
}

#[test]
fn only_a_retained_advance_alone_can_be_superseded() {
    let signed = |instructions: Vec<AdvanceSccpLightClientV1>| {
        let network = iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed([12; 32])),
        );
        let transaction = TransactionBuilder::new(
            network,
            AccountId::new(key().public_key().clone()),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions(instructions.into_iter().map(InstructionBox::from))
        .sign(key().private_key());
        // The journal holds the bytes.
        SignedTransaction::decode_all_versioned(&transaction.encode_wire_v1().unwrap()).unwrap()
    };
    let one = signed(vec![period(1_868)]);
    assert_eq!(sole_advance(&one), Some(&period(1_868)));
    assert!(sole_advance(&signed(vec![period(1_868), period(1_869)])).is_none());
    // A backfill brings headers and no epoch.
    let backfill = advance(
        SccpNetworkV1::EthereumMainnet,
        &SccpLcAdvanceV1::Backfill {
            segment: SccpLcSegmentV1::Ethereum(EthereumHeaderSegmentV1 {
                headers: Vec::new(),
            }),
        },
    );
    assert!(sole_advance(&signed(vec![backfill])).is_none());
}
