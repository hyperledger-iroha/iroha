//! Solana JSON-RPC and the reads behind a validator's statements (`specs/sccp.md` §4.13.6).
//!
//! [`SolanaClient`] reads finalized accounts for wallets, keepers and validators. Its answers are
//! untrusted like every other answer of this crate.
//!
//! [`SolanaWitness`] is what a committee member signs from. Nothing verifies such a statement
//! later, so two endpoints of different origins must give the same answer, and any endpoint that
//! contradicts them stops the signature.

use std::{fmt, num::NonZeroU32, sync::OnceLock, thread};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use iroha_config::parameters::actual::{SccpLightClientKeeper, SccpSecretHeader};
use iroha_sccp::solana::{
    address,
    member::{SolanaAccountV1, SolanaReads},
};
use norito::json::{Map, Value};
use reqwest::Url;

use crate::{
    endpoints::{EndpointSet, FailoverPolicy},
    http::{
        HttpConfig, HttpTransport, RpcError, expect_object, invalid_response, optional, required,
        required_array, required_str,
    },
};

pub mod addresses;
pub mod history;
mod program;
mod wallet;
pub use program::{SolanaProgramError, code_hash, final_code};
pub use wallet::{SolanaOutcomeV1, SolanaTrialV1, transaction_id};

/// Account of the clock (`SysvarC1ock11111111111111111111111111111111`).
pub const CLOCK_ACCOUNT: [u8; 32] = [
    6, 167, 213, 23, 24, 199, 116, 201, 40, 86, 99, 152, 105, 29, 94, 182, 139, 94, 184, 163, 155,
    75, 109, 92, 115, 85, 91, 33, 0, 0, 0, 0,
];
/// Owner of the clock (`Sysvar1111111111111111111111111111111111111`).
pub const SYSVAR_OWNER: [u8; 32] = [
    6, 167, 213, 23, 24, 117, 247, 41, 199, 61, 147, 64, 143, 33, 97, 32, 6, 126, 216, 140, 118,
    224, 140, 40, 127, 193, 148, 96, 0, 0, 0, 0,
];
/// Bytes of the clock: slot, epoch start, epoch, leader schedule epoch and time.
const CLOCK_BYTES: usize = 40;
/// Longest answer that a validator reads; a record has less than one KiB.
const WITNESS_RESPONSE_BYTES: usize = 64 * 1024;
/// Endpoints that must agree before a validator signs.
pub const WITNESS_AGREEMENT: usize = 2;

/// JSON-RPC client of one Solana cluster. It reads at `finalized` commitment only.
#[derive(Debug)]
pub struct SolanaClient {
    transport: HttpTransport,
}

impl SolanaClient {
    /// A client over `transport`.
    pub fn new(transport: HttpTransport) -> Self {
        Self { transport }
    }

    /// The underlying transport.
    pub fn transport(&self) -> &HttpTransport {
        &self.transport
    }

    /// `getGenesisHash`: which cluster the endpoint serves.
    ///
    /// # Errors
    /// Any [`RpcError`].
    pub fn genesis_hash(&self) -> Result<[u8; 32], RpcError> {
        self.transport
            .json_rpc_then("getGenesisHash", Vec::new(), |value| {
                value
                    .as_str()
                    .and_then(address::decode)
                    .ok_or_else(|| invalid_response("getGenesisHash is not a hash"))
            })
    }

    /// `getAccountInfo`: the finalized account at `address`, if there is one.
    ///
    /// # Errors
    /// Any [`RpcError`].
    pub fn account(&self, address: &[u8; 32]) -> Result<Option<SolanaAccountV1>, RpcError> {
        let mut config = Map::new();
        config.insert("encoding".to_owned(), Value::from("base64"));
        config.insert("commitment".to_owned(), Value::from("finalized"));
        let params = vec![Value::from(address::encode(address)), Value::Object(config)];
        self.transport
            .json_rpc_then("getAccountInfo", params, |value| account_answer(&value))
    }

    /// The finalized clock in seconds since 1970.
    ///
    /// # Errors
    /// Any [`RpcError`], also when the account is missing or no clock.
    pub fn clock_seconds(&self) -> Result<u64, RpcError> {
        self.account(&CLOCK_ACCOUNT)?
            .as_ref()
            .and_then(clock_time)
            .ok_or_else(|| invalid_response("the endpoint returned no Solana clock"))
    }
}

fn base64_text(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

fn account_answer(value: &Value) -> Result<Option<SolanaAccountV1>, RpcError> {
    const WHAT: &str = "getAccountInfo";
    let answer = expect_object(value, WHAT)?;
    // Without its context a bare `null` could be an error of a proxy.
    expect_object(required(answer, "context", WHAT)?, WHAT)?;
    if !answer.contains_key("value") {
        return Err(invalid_response("getAccountInfo lacks `value`"));
    }
    let Some(account) = optional(answer, "value") else {
        return Ok(None);
    };
    let account = expect_object(account, WHAT)?;
    let owner = address::decode(required_str(account, "owner", WHAT)?)
        .ok_or_else(|| invalid_response("getAccountInfo.owner is no address"))?;
    let [data, encoding] = required_array(account, "data", WHAT)? else {
        return Err(invalid_response("getAccountInfo.data is no pair"));
    };
    if encoding.as_str() != Some("base64") {
        return Err(invalid_response("getAccountInfo.data is not base64"));
    }
    let data = data
        .as_str()
        .and_then(|text| STANDARD.decode(text).ok())
        .ok_or_else(|| invalid_response("getAccountInfo.data does not decode"))?;
    Ok(Some(SolanaAccountV1 { owner, data }))
}

fn clock_time(account: &SolanaAccountV1) -> Option<u64> {
    if account.owner != SYSVAR_OWNER || account.data.len() != CLOCK_BYTES {
        return None;
    }
    let time = account.data.last_chunk::<8>()?;
    u64::try_from(i64::from_le_bytes(*time)).ok()
}

/// Why a committee member does not sign.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WitnessError {
    /// Fewer than [`WITNESS_AGREEMENT`] endpoints of different origins are configured.
    TooFewEndpoints,
    /// Too few endpoints of the right cluster gave an answer, or gave the same one.
    NoAgreement {
        /// Endpoints that gave the best supported answer.
        agreeing: usize,
    },
    /// Two endpoints returned different contents for one account.
    Contradiction,
}

impl fmt::Display for WitnessError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooFewEndpoints => write!(
                formatter,
                "attesting Solana events needs {WITNESS_AGREEMENT} endpoints of different origins"
            ),
            Self::NoAgreement { agreeing } => write!(
                formatter,
                "{agreeing} Solana endpoints agree, but {WITNESS_AGREEMENT} must"
            ),
            Self::Contradiction => {
                formatter.write_str("Solana endpoints return different contents for one account")
            }
        }
    }
}

impl std::error::Error for WitnessError {}

/// One endpoint of a witness.
#[derive(Debug)]
struct Source {
    client: SolanaClient,
    /// Whether the endpoint serves the expected cluster, once it said so.
    right_cluster: OnceLock<bool>,
}

impl Source {
    fn serves(&self, genesis_hash: &[u8; 32]) -> bool {
        if let Some(known) = self.right_cluster.get() {
            return *known;
        }
        // A failed request says nothing, so it is asked again next time.
        self.client
            .genesis_hash()
            .is_ok_and(|found| *self.right_cluster.get_or_init(|| found == *genesis_hash))
    }
}

/// Reads Solana for a committee member from several endpoints at once.
#[derive(Debug)]
pub struct SolanaWitness {
    sources: Vec<Source>,
    genesis_hash: [u8; 32],
}

impl SolanaWitness {
    /// A witness of the cluster with `genesis_hash`. Endpoints that share an origin count as one,
    /// because one operator answers for all of them.
    ///
    /// Call it off async worker threads, like [`HttpTransport::new`].
    ///
    /// # Errors
    /// [`RpcError::InvalidRequest`] for too few origins, or any error of the endpoint list.
    pub fn new(
        urls: &[Url],
        secret_headers: &[SccpSecretHeader],
        config: HttpConfig,
        genesis_hash: [u8; 32],
    ) -> Result<Self, RpcError> {
        let mut sources: Vec<Source> = Vec::with_capacity(urls.len());
        for url in urls {
            let endpoints = EndpointSet::new([url.clone()], secret_headers)?;
            let origin = endpoints.preferred_endpoint().origin();
            let known = sources.iter().any(|source| {
                source
                    .client
                    .transport()
                    .endpoints()
                    .preferred_endpoint()
                    .origin()
                    == origin
            });
            if known {
                continue;
            }
            let transport = HttpTransport::new(
                endpoints,
                config.with_max_response_bytes(WITNESS_RESPONSE_BYTES),
                // One attempt: the other endpoints answer meanwhile, and the caller asks again.
                FailoverPolicy {
                    rounds: NonZeroU32::MIN,
                    ..FailoverPolicy::default()
                },
            )?;
            sources.push(Source {
                client: SolanaClient::new(transport),
                right_cluster: OnceLock::new(),
            });
        }
        if sources.len() < WITNESS_AGREEMENT {
            return Err(RpcError::InvalidRequest(
                WitnessError::TooFewEndpoints.to_string(),
            ));
        }
        Ok(Self {
            sources,
            genesis_hash,
        })
    }

    /// The witness of a node with the endpoints of `[sccp.light_client_keeper]`.
    ///
    /// # Errors
    /// As [`Self::new`].
    pub fn from_keeper_config(
        keeper: &SccpLightClientKeeper,
        genesis_hash: [u8; 32],
    ) -> Result<Self, RpcError> {
        Self::new(
            &keeper.endpoints.solana,
            &keeper.secret_headers,
            HttpConfig::from_keeper_config(keeper),
            genesis_hash,
        )
    }

    /// Ask every endpoint of the right cluster at the same time and keep the answers.
    fn ask<T: Send>(&self, read: impl Fn(&SolanaClient) -> Result<T, RpcError> + Sync) -> Vec<T> {
        thread::scope(|scope| {
            let readers: Vec<_> = self
                .sources
                .iter()
                .map(|source| {
                    let read = &read;
                    scope.spawn(move || {
                        source
                            .serves(&self.genesis_hash)
                            .then(|| read(&source.client).ok())
                            .flatten()
                    })
                })
                .collect();
            readers
                .into_iter()
                .filter_map(|reader| reader.join().ok().flatten())
                .collect()
        })
    }

    /// The finalized account at `address`, as at least two endpoints return it.
    ///
    /// For immutable accounts only: an endpoint that has not seen the account yet is ignored,
    /// but different contents are a contradiction.
    ///
    /// # Errors
    /// Any [`WitnessError`].
    pub fn immutable_account(&self, address: &[u8; 32]) -> Result<SolanaAccountV1, WitnessError> {
        let answers = self.ask(|client| client.account(address));
        agreed_account(answers.into_iter().flatten().collect())
    }

    /// The newest time that the finalized clock has reached at two endpoints.
    ///
    /// # Errors
    /// Any [`WitnessError`].
    pub fn clock_seconds(&self) -> Result<u64, WitnessError> {
        agreed_clock(self.ask(SolanaClient::clock_seconds))
    }
}

impl SolanaReads for SolanaWitness {
    fn account(&self, address: &[u8; 32]) -> Result<SolanaAccountV1, String> {
        self.immutable_account(address)
            .map_err(|error| error.to_string())
    }

    fn clock_seconds(&self) -> Result<u64, String> {
        Self::clock_seconds(self).map_err(|error| error.to_string())
    }
}

fn agreed_account(mut answers: Vec<SolanaAccountV1>) -> Result<SolanaAccountV1, WitnessError> {
    let agreeing = answers.len();
    let Some(account) = answers.pop() else {
        return Err(WitnessError::NoAgreement { agreeing });
    };
    if answers.iter().any(|other| *other != account) {
        return Err(WitnessError::Contradiction);
    }
    if agreeing < WITNESS_AGREEMENT {
        return Err(WitnessError::NoAgreement { agreeing });
    }
    Ok(account)
}

fn agreed_clock(mut answers: Vec<u64>) -> Result<u64, WitnessError> {
    answers.sort_unstable_by(|left, right| right.cmp(left));
    answers
        .get(WITNESS_AGREEMENT - 1)
        .copied()
        .ok_or(WitnessError::NoAgreement {
            agreeing: answers.len(),
        })
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read as _, Write as _},
        net::TcpListener,
        time::Duration,
    };

    use iroha_sccp::solana::{
        record::{SolanaEventV1, SolanaRecordError, SolanaRecordV1},
        route::SolanaRouteV1,
    };

    use super::{
        addresses::{burn_record, checkpoint_record, inbound_record},
        *,
    };
    use crate::http::decode_json_rpc_response;

    const GENESIS: [u8; 32] = [9; 32];
    const PROGRAM: [u8; 32] = [4; 32];
    const RECORD: [u8; 32] = [5; 32];
    const NOW: i64 = 1_798_700_123;

    /// What one stand-in endpoint answers.
    #[derive(Clone)]
    struct Answers {
        genesis: [u8; 32],
        record: Option<Vec<u8>>,
        clock: i64,
    }

    impl Answers {
        fn new() -> Self {
            Self {
                genesis: GENESIS,
                record: Some(b"a record".to_vec()),
                clock: NOW,
            }
        }

        fn result(&self, request: &str) -> String {
            if request.contains("getGenesisHash") {
                return format!("\"{}\"", address::encode(&self.genesis));
            }
            assert!(request.contains("\"finalized\""), "{request}");
            let account = if request.contains(&address::encode(&CLOCK_ACCOUNT)) {
                let clock = [vec![0; CLOCK_BYTES - 8], self.clock.to_le_bytes().to_vec()].concat();
                Some((SYSVAR_OWNER, clock))
            } else {
                self.record.clone().map(|data| (PROGRAM, data))
            };
            let value = account.map_or_else(
                || "null".to_owned(),
                |(owner, data)| {
                    format!(
                        r#"{{"data":["{}","base64"],"owner":"{}","lamports":1}}"#,
                        STANDARD.encode(data),
                        address::encode(&owner)
                    )
                },
            );
            format!(r#"{{"context":{{"slot":1}},"value":{value}}}"#)
        }

        /// Serve on a loopback port until the test process ends.
        fn serve(self) -> Url {
            let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
            let port = listener.local_addr().expect("an address").port();
            thread::spawn(move || {
                for stream in listener.incoming() {
                    let mut stream = stream.expect("a connection");
                    let mut request = Vec::new();
                    let mut chunk = [0; 4096];
                    while !request.ends_with(b"}") {
                        let read = stream.read(&mut chunk).expect("a request");
                        if read == 0 {
                            break;
                        }
                        request.extend_from_slice(&chunk[..read]);
                    }
                    let request = String::from_utf8(request).expect("text");
                    let Some((_, body)) = request.split_once("\r\n\r\n") else {
                        continue;
                    };
                    let id = norito::json::parse_value(body)
                        .expect("JSON")
                        .as_object()
                        .and_then(|call| call.get("id"))
                        .and_then(Value::as_u64)
                        .expect("an id");
                    let answer = format!(
                        r#"{{"jsonrpc":"2.0","id":{id},"result":{}}}"#,
                        self.result(body)
                    );
                    write!(
                        stream,
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                         content-length: {}\r\nconnection: close\r\n\r\n{answer}",
                        answer.len()
                    )
                    .expect("an answer");
                }
            });
            Url::parse(&format!("http://127.0.0.1:{port}")).expect("a URL")
        }
    }

    fn witness(answers: impl IntoIterator<Item = Answers>) -> SolanaWitness {
        let urls: Vec<_> = answers.into_iter().map(Answers::serve).collect();
        SolanaWitness::new(&urls, &[], config(), GENESIS).expect("a witness")
    }

    fn config() -> HttpConfig {
        HttpConfig {
            request_timeout: Duration::from_secs(10),
            max_response_bytes: None,
        }
    }

    fn time(seconds: i64) -> u64 {
        u64::try_from(seconds).expect("a time after 1970")
    }

    #[test]
    fn the_clock_accounts_have_their_published_addresses() {
        assert_eq!(
            address::encode(&CLOCK_ACCOUNT),
            "SysvarC1ock11111111111111111111111111111111"
        );
        assert_eq!(
            address::encode(&SYSVAR_OWNER),
            "Sysvar1111111111111111111111111111111111111"
        );
    }

    #[test]
    fn the_compiled_endpoints_make_a_witness_and_one_operator_does_not() {
        let mut keeper = SccpLightClientKeeper::default();
        let witness = SolanaWitness::from_keeper_config(&keeper, GENESIS).expect("a witness");
        assert!(witness.sources.len() >= WITNESS_AGREEMENT);
        keeper.endpoints.solana.truncate(1);
        SolanaWitness::from_keeper_config(&keeper, GENESIS).expect_err("a single operator");
    }

    #[test]
    fn two_agreeing_endpoints_are_enough() {
        let mut late = Answers::new();
        late.record = None;
        late.clock = NOW - 60;
        let witness = witness([Answers::new(), late, Answers::new()]);
        assert_eq!(
            witness.immutable_account(&RECORD),
            Ok(SolanaAccountV1 {
                owner: PROGRAM,
                data: b"a record".to_vec(),
            })
        );
        assert_eq!(witness.clock_seconds(), Ok(time(NOW)));
    }

    #[test]
    fn one_endpoint_alone_never_convinces() {
        let mut other_cluster = Answers::new();
        other_cluster.genesis = [8; 32];
        let mut late = Answers::new();
        late.record = None;
        late.clock = NOW - 60;
        let refusal = Err(WitnessError::NoAgreement { agreeing: 1 });
        assert_eq!(
            witness([Answers::new(), other_cluster]).immutable_account(&RECORD),
            refusal
        );
        let witness = witness([Answers::new(), late]);
        assert_eq!(witness.immutable_account(&RECORD), refusal);
        // The clock that both have reached counts, not the one that a single endpoint claims.
        assert_eq!(witness.clock_seconds(), Ok(time(NOW - 60)));
    }

    #[test]
    fn a_contradiction_stops_the_signature() {
        let mut liar = Answers::new();
        liar.record = Some(b"another record".to_vec());
        assert_eq!(
            witness([Answers::new(), Answers::new(), liar]).immutable_account(&RECORD),
            Err(WitnessError::Contradiction)
        );
    }

    #[test]
    fn endpoints_of_one_origin_count_once() {
        let url = Answers::new().serve();
        let same = url.join("another/key").expect("a URL");
        assert!(matches!(
            SolanaWitness::new(&[url, same], &[], config(), GENESIS),
            Err(RpcError::InvalidRequest(_))
        ));
    }

    #[test]
    fn malformed_accounts_are_refused() {
        let owner = address::encode(&PROGRAM);
        let answer = |value: &str| {
            let text = format!(r#"{{"context":{{"slot":1}},"value":{value}}}"#);
            account_answer(&norito::json::parse_value(&text).expect("JSON"))
        };
        assert_eq!(answer("null").expect("an answer"), None);
        for value in [
            r#"{"data":["AA==","base64"]}"#.to_owned(),
            format!(r#"{{"data":["AA==","base58"],"owner":"{owner}"}}"#),
            format!(r#"{{"data":["AA","base64"],"owner":"{owner}"}}"#),
            format!(r#"{{"data":["AA=="],"owner":"{owner}"}}"#),
            r#"{"data":["AA==","base64"],"owner":"1"}"#.to_owned(),
        ] {
            assert!(answer(&value).is_err(), "{value}");
        }
        for text in ["null", r#"{"value":null}"#, r#"{"context":{"slot":1}}"#] {
            let value = norito::json::parse_value(text).expect("JSON");
            assert!(account_answer(&value).is_err(), "{text}");
        }
    }

    #[test]
    fn only_a_clock_tells_the_time() {
        let mut data = vec![0; CLOCK_BYTES];
        data[CLOCK_BYTES - 8..].copy_from_slice(&NOW.to_le_bytes());
        let clock = SolanaAccountV1 {
            owner: SYSVAR_OWNER,
            data,
        };
        assert_eq!(clock_time(&clock), Some(time(NOW)));
        let mut foreign = clock.clone();
        foreign.owner = PROGRAM;
        let mut long = clock.clone();
        long.data.push(0);
        let mut negative = clock;
        negative.data[CLOCK_BYTES - 1] = 0x80;
        for account in [foreign, long, negative] {
            assert_eq!(clock_time(&account), None);
        }
    }

    /// `fixtures/sccp/rpc/solana` holds what a real validator answered about the real program.
    #[test]
    fn the_answers_of_a_real_validator_are_understood() {
        let fixture = norito::json::parse_value(include_str!(
            "../../../fixtures/sccp/rpc/solana/local_validator_v1.json"
        ))
        .expect("the captured answers");
        let key = |name: &str| {
            address::decode(fixture[name].as_str().expect("a string")).expect("an address")
        };
        let result = |name: &str| {
            let text = fixture["answers"][name].as_str().expect("an answer");
            let answer = norito::json::parse_value(text).expect("JSON");
            decode_json_rpc_response(answer, Some(7), "local")
        };
        let account = |key: [u8; 32]| {
            account_answer(&result(&address::encode(&key)).expect("a result")).expect("an account")
        };

        let genesis = result("genesis").expect("a result");
        assert!(genesis.as_str().and_then(address::decode).is_some());
        assert!(matches!(
            result("refused"),
            Err(RpcError::JsonRpc { code: -32602, .. })
        ));
        assert_eq!(account([7; 32]), None);
        let clock = account(CLOCK_ACCOUNT).expect("the clock");
        let now = clock_time(&clock).expect("a time");

        let (program, route) = (key("program"), key("route"));
        let of_route = account(route).expect("the route");
        assert_eq!(of_route.owner, program);
        assert_eq!(
            SolanaRecordV1::parse(&of_route.data),
            Err(SolanaRecordError::UnknownMagic)
        );
        // The scenario ends with 31 keys and a second header of height 1201, which stopped the route.
        let state = SolanaRouteV1::parse(&route, &of_route.data).expect("a route");
        assert_eq!(
            iroha_sccp::solana::address::route(&program, &state.params),
            Some(route)
        );
        assert_eq!(addresses::mint(&program, &route), Some(state.mint));
        assert_eq!((state.revision, state.supply_cap), (1, 10_000_000_000));
        assert_eq!(state.keys.len(), 31);
        let committee = state.committee;
        assert_eq!((committee.generation, committee.high), (7, 1_201));
        assert!(committee.equivocated && committee.until_ms == 0);
        assert_eq!((state.parliament_paused, state.control_nonce), (false, 2));
        // An answer is found only under the address that this crate derives for the record.
        let record = |found: Option<[u8; 32]>| {
            let account = account(found.expect("an address")).expect("a record");
            assert_eq!(account.owner, program);
            let record = SolanaRecordV1::parse(&account.data).expect("a record");
            assert_eq!(record.route, route);
            assert!((now - 600..=now).contains(&(record.time_ms / 1_000)));
            account.data
        };
        let event = |data: &[u8]| format!("{:?}", SolanaRecordV1::parse(data).map(|it| it.event));
        let burn = record(burn_record(&program, &route, &key("owner"), 0));
        assert!(matches!(
            SolanaRecordV1::parse(&burn).expect("a burn").event,
            SolanaEventV1::Burn { payload, .. } if payload.len() == 129
        ));
        for (height, generation) in [(1_010, None), (1_100, Some(6))] {
            let data = record(checkpoint_record(&program, &route, height));
            assert!(
                matches!(
                    SolanaRecordV1::parse(&data).expect("a checkpoint").event,
                    SolanaEventV1::Checkpoint { height: found, installed, .. }
                        if found == height && installed.map(|it| it.generation) == generation
                ),
                "{}",
                event(&data)
            );
        }
        let ended = |nonce| record(inbound_record(&program, &route, nonce));
        let [minted, expired, frozen] = [ended(0), ended(1), ended(9)];
        assert!(matches!(
            SolanaRecordV1::parse(&minted).expect("a mint").event,
            SolanaEventV1::Mint { nonce: 0, .. }
        ));
        for (data, nonce, names_message) in [(expired, 1, true), (frozen, 9, false)] {
            assert!(
                matches!(
                    SolanaRecordV1::parse(&data).expect("a void").event,
                    SolanaEventV1::Void { nonce: found, message_id }
                        if found == nonce && message_id.is_some() == names_message
                ),
                "{}",
                event(&data)
            );
        }
    }
}
