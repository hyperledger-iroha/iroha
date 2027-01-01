//! The command line's Solana reads against answers that a real validator gave about the real
//! program (`fixtures/sccp/rpc/solana`), and the rules that decide how a step ended.

use std::{
    io::{Read as _, Write as _},
    net::TcpListener,
    time::Duration,
};

use iroha::data_model::bridge::SccpNetworkV1;
use iroha_sccp_rpc::HttpConfig;
use norito::json::Value;

use super::*;

/// The captured route stored a certificate of this height.
const HEIGHT: u64 = 1_100;

struct Captured(Value);

impl Captured {
    fn new() -> Self {
        Self(
            norito::json::parse_value(include_str!(
                "../../../../../fixtures/sccp/rpc/solana/local_validator_v1.json"
            ))
            .unwrap(),
        )
    }

    fn key(&self, name: &str) -> [u8; 32] {
        address::decode(self.0[name].as_str().unwrap()).unwrap()
    }

    /// The `result` member of the captured answer about `account`.
    fn result(&self, account: &str) -> Option<String> {
        let answer = norito::json::parse_value(self.0["answers"][account].as_str()?).unwrap();
        Some(norito::json::to_json(&answer["result"]).unwrap())
    }

    /// An endpoint that repeats the captured answers until the test process ends.
    fn serve(self) -> SolanaClient {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = Vec::new();
                let mut chunk = [0; 4_096];
                while !request.ends_with(b"}") {
                    let read = stream.read(&mut chunk).unwrap();
                    if read == 0 {
                        break;
                    }
                    request.extend_from_slice(&chunk[..read]);
                }
                let request = String::from_utf8(request).unwrap();
                let Some((_, body)) = request.split_once("\r\n\r\n") else {
                    continue;
                };
                let call = norito::json::parse_value(body).unwrap();
                assert_eq!(call["method"].as_str(), Some("getAccountInfo"));
                assert!(body.contains("\"finalized\""), "{body}");
                let result = self
                    .result(call["params"][0].as_str().unwrap())
                    .unwrap_or_else(|| r#"{"context":{"slot":1},"value":null}"#.to_owned());
                let answer = format!(
                    r#"{{"jsonrpc":"2.0","id":{},"result":{result}}}"#,
                    call["id"].as_u64().unwrap()
                );
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{answer}",
                    answer.len()
                )
                .unwrap();
            }
        });
        let transport = HttpTransport::new(
            EndpointSet::parse(&[url.as_str()], &[]).unwrap(),
            HttpConfig {
                request_timeout: Duration::from_secs(10),
                max_response_bytes: None,
            },
            FailoverPolicy::default(),
        )
        .unwrap();
        SolanaClient::new(transport)
    }

    fn destination(self, route_revision: u32) -> SolanaDestination {
        let (program, route) = (self.key("program"), self.key("route"));
        SolanaDestination {
            deployment: SolanaDeploymentV1::new(program, route).unwrap(),
            program,
            destination: DestinationV1 {
                network: SccpNetworkV1::SolanaMainnet,
                route_revision,
                destination_word: route,
            },
            timeout: Duration::from_secs(1),
            interval: Duration::from_millis(1),
            client: self.serve(),
        }
    }
}

const fn settled(nonce: u64, message_id: [u8; 32], void: bool) -> SolanaEffect {
    SolanaEffect::Settled {
        nonce,
        message_id,
        void,
    }
}

/// A record of `event` as the program writes it (§5.6).
fn record(magic: &[u8; 8], fields: &[&[u8]]) -> Vec<u8> {
    let mut data = [magic.as_slice(), &[3; 32], &5_000_u64.to_be_bytes()].concat();
    for field in fields {
        data.extend_from_slice(field);
    }
    data
}

#[test]
fn a_captured_route_is_observed() {
    let captured = Captured::new();
    let owner = captured.key("owner");
    let destination = captured.destination(1);
    let observed = destination.observe([HEIGHT, HEIGHT + 1]).unwrap();
    assert_eq!(observed.route.keys.len(), 31);
    // Only the stored certificate can be named instead of being sent again.
    assert_eq!(observed.checkpoints.keys().collect::<Vec<_>>(), [&HEIGHT]);
    assert_eq!(observed.usage(HEIGHT), CertificateUseV1::Checkpoint);
    assert_eq!(observed.usage(HEIGHT + 1), CertificateUseV1::Inline);
    assert!(!observed.is_paused());
    assert_eq!(observed.control().control_nonce, 2);
    let context = observed.context(destination.destination);
    assert_eq!(context.ton_keys, Some(observed.route.keys.as_slice()));
    assert_eq!(context.now_ms % 1_000, 0);

    let monitored = destination.monitor_observe(Some(5)).unwrap();
    assert_eq!(monitored.committee, observed.route.committee);
    assert_eq!(monitored.network, observed.route.network_id);
    assert!(!monitored.pause.effective);
    // This owner holds none of the token: the capture has no such account.
    assert_eq!(destination.balance(&owner).unwrap(), 0);
}

#[test]
fn a_route_of_another_revision_is_refused() {
    let error = Captured::new().destination(2).observe([]).err().unwrap();
    assert!(error.to_string().contains("another revision"), "{error}");
}

#[test]
fn captured_records_decide_how_a_step_ended() {
    let captured = Captured::new();
    let (owner, route) = (captured.key("owner"), captured.key("route"));
    let destination = captured.destination(1);
    let seen = |effect: &SolanaEffect| destination.seen(effect).unwrap();

    let (id, data) = destination.checkpoint(HEIGHT).unwrap().unwrap();
    let stored = |id| SolanaEffect::Checkpoint { height: HEIGHT, id };
    assert_eq!(seen(&stored(id)), Seen::Applied(data));
    assert!(matches!(seen(&stored([1; 32])), Seen::Excluded(why) if why.contains("evidence")));
    let later = SolanaEffect::Checkpoint {
        height: HEIGHT + 1,
        id,
    };
    assert_eq!(seen(&later), Seen::Absent);

    let address = destination.record_address(&settled(0, id, false)).unwrap();
    let account = destination.owned(address.unwrap()).unwrap().unwrap();
    let SolanaEventV1::Mint { message_id, .. } =
        SolanaRecordV1::parse(&account.data).unwrap().event
    else {
        panic!("nonce 0 was minted");
    };
    assert!(matches!(
        seen(&settled(0, message_id, false)),
        Seen::Applied(_)
    ));
    assert!(matches!(
        seen(&settled(0, message_id, true)),
        Seen::Excluded(_)
    ));
    assert!(matches!(
        seen(&settled(0, [1; 32], false)),
        Seen::Excluded(_)
    ));
    assert_eq!(seen(&settled(4, message_id, false)), Seen::Absent);
    destination.require_open(4, message_id, false).unwrap();
    for void in [false, true] {
        let error = destination.require_open(0, message_id, void).unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&address::encode(&address.unwrap())),
            "{error}"
        );
    }
    // The program cannot know the message of a frozen route's nonce.
    assert!(matches!(seen(&settled(9, [1; 32], true)), Seen::Applied(_)));

    for (nonce, applied) in [(1, true), (2, true), (3, false)] {
        let found = seen(&SolanaEffect::Control { nonce });
        assert_eq!(matches!(found, Seen::Applied(_)), applied, "{nonce}");
    }
    assert!(matches!(
        seen(&SolanaEffect::Opened { route }),
        Seen::Applied(_)
    ));

    let burned = |nonce, amount| SolanaEffect::Burned {
        owner,
        nonce,
        amount,
        recipient: vec![1],
    };
    assert_eq!(seen(&burned(1, 1)), Seen::Absent);
    assert!(matches!(seen(&burned(0, 1)), Seen::Excluded(why) if why.contains("another amount")));
}

#[test]
fn a_record_counts_only_for_its_own_effect() {
    let id = [7; 32];
    let nonce = 4_u64.to_be_bytes();
    let minted = record(b"SCCPMNT1", &[&nonce, &id]);
    let voided = record(b"SCCPVOD1", &[&nonce, &id]);
    let frozen = record(b"SCCPVOD1", &[&nonce, &[0; 32]]);
    let judged = |effect: &SolanaEffect, data: &Vec<u8>| judge(effect, &[3; 32], data.clone());
    for (data, void) in [(&minted, false), (&voided, true), (&frozen, true)] {
        let found = judged(&settled(4, id, void), data).unwrap();
        assert_eq!(found, Seen::Applied(data.clone()));
        let opposite = judged(&settled(4, id, !void), data).unwrap();
        assert!(matches!(opposite, Seen::Excluded(_)));
    }
    let other = judged(&settled(4, [8; 32], true), &voided).unwrap();
    assert!(matches!(other, Seen::Excluded(_)));
    // An address never holds these; an endpoint that says so is not believed.
    assert!(judged(&settled(5, id, false), &minted).is_err());
    assert!(judged(&SolanaEffect::Checkpoint { height: 4, id }, &minted).is_err());
    assert!(judge(&settled(4, id, false), &[2; 32], minted.clone()).is_err());
    assert!(judged(&settled(4, id, false), &minted[..79].to_vec()).is_err());
}

#[test]
fn a_retained_effect_is_read_back_unchanged() {
    let route = [1; 32];
    for effect in [
        SolanaEffect::Opened { route },
        SolanaEffect::Checkpoint {
            height: u64::MAX,
            id: [2; 32],
        },
        SolanaEffect::Control { nonce: 3 },
        settled(4, [5; 32], true),
        SolanaEffect::Burned {
            owner: [6; 32],
            nonce: u64::MAX,
            amount: 8,
            recipient: vec![9; 70],
        },
    ] {
        let json = norito::json::to_json(&effect).unwrap();
        let read: SolanaEffect = norito::json::from_json(&json).unwrap();
        assert_eq!(read, effect);
        let call = Call {
            instruction: InstructionV1 {
                program: [1; 32],
                accounts: Vec::new(),
                data: Vec::new(),
            },
            effect,
        };
        assert_eq!(call.stores_certificate(), json.contains("checkpoint"));
    }
}

#[test]
fn only_the_wallets_own_tokens_count() {
    let (mint, wallet) = ([1; 32], [2; 32]);
    let account = |owner, holder: [u8; 32]| SolanaAccountV1 {
        owner,
        data: [mint.as_slice(), &holder, &77_u64.to_le_bytes(), &[0; 93]].concat(),
    };
    let own = account(addresses::TOKEN_PROGRAM, wallet);
    assert_eq!(token_units(&own, &mint, &wallet), Some(77));
    assert_eq!(token_units(&own, &wallet, &wallet), None);
    let foreign = account(addresses::TOKEN_PROGRAM, mint);
    assert_eq!(token_units(&foreign, &mint, &wallet), None);
    let imitation = account([9; 32], wallet);
    assert_eq!(token_units(&imitation, &mint, &wallet), None);
    let short = SolanaAccountV1 {
        data: own.data[..70].to_vec(),
        ..own
    };
    assert_eq!(token_units(&short, &mint, &wallet), None);
}

#[test]
fn a_budget_stays_within_one_transaction() {
    assert_eq!(budget(0), 1_000);
    assert_eq!(budget(688_450), 758_295);
    for used in [1_399_000, u64::from(u32::MAX) + 1, u64::MAX] {
        assert_eq!(budget(used), MOST_UNITS);
    }
}

#[test]
fn addresses_and_endpoints_are_parsed() {
    assert_eq!(parse_address(&address::encode(&[7; 32])).unwrap(), [7; 32]);
    assert!(parse_address(&"07".repeat(32)).is_err());
    let config = SccpClientConfig::from_user(
        iroha::config::sccp::SccpClientConfigUser::default(),
        std::path::Path::new("target/sccp-continuation/solana-test-journal"),
    )
    .unwrap();
    let client = connect_client(&config, " http://127.0.0.1:1 , http://127.0.0.1:2 ").unwrap();
    assert_eq!(client.transport().endpoints().len(), 2);
    assert!(connect_client(&config, "").is_ok());
    assert!(connect_client(&config, "no address").is_err());
}
