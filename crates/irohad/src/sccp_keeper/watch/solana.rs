//! The certificates that transactions submitted to a Solana bridge.
//!
//! RPC nodes find the transactions of a bridge by its address, which anyone can name in theirs, so
//! a scan reads strangers' transactions too. Like the scans of the other chains it cannot notice
//! what an endpoint leaves out.

use iroha_data_model::sccp::deployment::SccpSolanaDeploymentV1;
use iroha_sccp::v1::solana_bridge::SolanaCertificateV1;
use iroha_sccp_rpc::solana::{SolanaInstruction, SolanaSignature, base58};

use super::*;

/// Transactions of one page.
pub(super) const PAGE: usize = 64;

/// A place in the history of a bridge: the transactions before this one, or, without a signature,
/// all of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Position {
    slot: u64,
    signature: Option<[u8; 64]>,
}

impl Position {
    fn before(transaction: &SolanaSignature) -> eyre::Result<Self> {
        let signature = base58::decode(&transaction.signature)
            .and_then(|bytes| <[u8; 64]>::try_from(bytes).ok())
            .ok_or(InvalidWatchData("malformed Solana signature"))?;
        Ok(Self {
            slot: transaction.slot,
            signature: Some(signature),
        })
    }

    fn text(&self) -> Option<String> {
        self.signature.map(|signature| base58::encode(&signature))
    }
}

/// A scan from the head that has not reached the inspected transactions yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Recent {
    /// Its newest transaction.
    tip: Position,
    /// Where it goes on.
    next: Position,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Cursor {
    /// Newest transaction of the last complete scan from the head.
    newest: Option<Position>,
    recent: Option<Recent>,
    /// Where the scan of the older history goes on.
    older: Option<Position>,
    deferred: Option<Deferred<Position>>,
}

impl Cursor {
    /// Read again what waited for a committee generation up to `generation`.
    pub(super) fn retry_deferred(&mut self, generation: u64) {
        // The scan has passed everything that waits, so going back skips nothing.
        if let Some(pending) = self.deferred.take_if(|p| p.generation <= generation) {
            self.older = Some(pending.newest);
        }
    }

    /// Inspect the transactions above the last scan, then older ones while `more` allows it.
    ///
    /// `read` returns a page between two signatures. `visit` inspects one transaction, with
    /// `false` while a submission is outstanding; it notes a generation that Taira does not have
    /// yet. Every inspected transaction is published at once.
    pub(super) fn scan(
        &mut self,
        mut more: impl FnMut() -> bool,
        mut read: impl FnMut(Option<&str>, Option<&str>) -> eyre::Result<Vec<SolanaSignature>>,
        mut visit: impl FnMut(&SolanaSignature, &mut Option<u64>) -> eyre::Result<bool>,
    ) -> eyre::Result<Held> {
        let mut inspect = |deferred: &mut Option<Deferred<Position>>,
                           from: Option<Position>,
                           transaction: &SolanaSignature|
         -> eyre::Result<Option<Position>> {
            let at = Position::before(transaction)?;
            let mut future = None;
            if !transaction.failed && !visit(transaction, &mut future)? {
                return Ok(None);
            }
            if let Some(generation) = future {
                let page = from.unwrap_or(Position {
                    slot: at.slot,
                    signature: None,
                });
                Deferred::record(deferred, generation, page, |at| at.slot);
            }
            Ok(Some(at))
        };
        let known = self.newest.and_then(|at| at.text());
        loop {
            let before = self.recent.and_then(|recent| recent.next.text());
            let page = read(before.as_deref(), known.as_deref())?;
            for transaction in &page {
                let from = self.recent.map(|recent| recent.next);
                let Some(next) = inspect(&mut self.deferred, from, transaction)? else {
                    return Ok(None);
                };
                let tip = self.recent.map_or(next, |recent| recent.tip);
                self.recent = Some(Recent { tip, next });
            }
            let done = page.len() < PAGE;
            if (done || self.newest.is_none())
                && let Some(Recent { tip, next }) = self.recent.take()
            {
                if self.newest.is_none() && !done {
                    self.older = Some(next);
                }
                self.newest = Some(tip);
                break;
            }
            if done || !more() {
                break;
            }
        }
        while let Some(from) = self.older {
            let page = match read(from.text().as_deref(), None) {
                Ok(page) => page,
                Err(error) => return held(error),
            };
            for transaction in &page {
                match inspect(&mut self.deferred, self.older, transaction) {
                    Ok(Some(next)) => self.older = Some(next),
                    Ok(None) => return Ok(None),
                    Err(error) => return held(error),
                }
            }
            if page.len() < PAGE {
                self.older = None;
            }
            if !more() {
                break;
            }
        }
        Ok(None)
    }
}

/// The certificates that the instructions of a transaction submitted to the bridge of
/// `deployment`.
fn certificates(
    instructions: &[SolanaInstruction],
    deployment: &SccpSolanaDeploymentV1,
) -> impl Iterator<Item = SubmitSccpForgeryEvidenceV1> {
    instructions
        .iter()
        .filter(|instruction| {
            instruction.program == deployment.program
                && instruction.accounts.get(1) == Some(&deployment.bridge)
        })
        .filter_map(|instruction| SolanaCertificateV1::from_instruction(&instruction.data))
        .map(|certificate| SubmitSccpForgeryEvidenceV1 {
            qc: certificate.qc,
            header: certificate.header,
            aggregate_signature: certificate.aggregate_signature,
            anchor: None,
        })
}

/// Read on in the history of the bridge and hand every certificate to `submit`, which returns
/// `false` while a submission is outstanding.
fn follow(
    client: &SolanaClient,
    deployment: &SccpSolanaDeploymentV1,
    cursor: &mut Cursor,
    control: SccpNativeReadControl<'_>,
    mut submit: impl FnMut(SubmitSccpForgeryEvidenceV1, &mut Option<u64>) -> eyre::Result<bool>,
) -> eyre::Result<Held> {
    cursor.scan(
        catch_up(control),
        |before, until| {
            check(control)?;
            let page = client.signatures_page(&deployment.bridge, PAGE, before, until)?;
            // A node that does not hold `before` answers as if the history ended there.
            if page.len() < PAGE
                && let Some(before) = before
            {
                check(control)?;
                if client.transaction(before)?.is_none() {
                    return Err(InvalidWatchData(
                        "Solana watch endpoint does not hold the inspected transactions",
                    )
                    .into());
                }
            }
            Ok(page)
        },
        |found, future| {
            check(control)?;
            let transaction = client
                .transaction(&found.signature)?
                .ok_or(InvalidWatchData("a listed Solana transaction is missing"))?;
            let Some(instructions) = transaction.instructions else {
                // Anyone can name the bridge in a transaction of a new format, so it must not
                // end the scan. The node needs an update to read it.
                iroha_logger::warn!(
                    signature = %found.signature,
                    slot = found.slot,
                    "the Solana watch skips a transaction of an unknown version"
                );
                return Ok(true);
            };
            for evidence in certificates(&instructions, deployment) {
                if !submit(evidence, future)? {
                    return Ok(false);
                }
            }
            Ok(true)
        },
    )
}

impl Lane {
    pub(super) fn poll_solana(
        &self,
        client: &SolanaClient,
        deployment: &SccpSolanaDeploymentV1,
        row: &mut Row,
        host: &NodeHost,
        control: SccpNativeReadControl<'_>,
    ) -> eyre::Result<Held> {
        check(control)?;
        let state = client.bridge(self.network, deployment)?.state;
        // The bridge never goes back to an older committee, so an older one is a lagging node's.
        if state.committee.generation >= row.generation {
            row.generation = state.committee.generation;
            row.until_ms = state.committee.until_ms;
        }
        follow(
            client,
            deployment,
            &mut row.solana,
            control,
            |evidence, future| inspect(host, evidence, &self.work, control, future),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signature(at: u64) -> String {
        base58::encode(&[u8::try_from(at).unwrap(); 64])
    }

    /// Transactions `1..=head`, one in each slot. Every tenth failed.
    struct History {
        head: u64,
        reads: usize,
        visited: Vec<u64>,
        /// Transactions whose certificate waits for a generation.
        future: Vec<(u64, u64)>,
        /// The transaction whose evidence is still being submitted.
        busy: Option<u64>,
    }

    impl History {
        fn new(head: u64) -> Self {
            Self {
                head,
                reads: 0,
                visited: Vec::new(),
                future: Vec::new(),
                busy: None,
            }
        }

        fn scan(&mut self, cursor: &mut Cursor, pages: usize) -> eyre::Result<Held> {
            let place = |text: Option<&str>| {
                text.map(|text| u64::from(base58::decode(text).expect("signature")[0]))
            };
            let head = self.head;
            let mut left = pages;
            let reads = &mut self.reads;
            cursor.scan(
                || {
                    left -= 1;
                    left > 0
                },
                |before, until| {
                    *reads += 1;
                    let above = place(before).unwrap_or(head + 1);
                    let below = place(until).unwrap_or(0);
                    Ok((below + 1..above)
                        .rev()
                        .take(PAGE)
                        .map(|slot| SolanaSignature {
                            signature: signature(slot),
                            slot,
                            failed: slot % 10 == 0,
                        })
                        .collect())
                },
                |found, future| {
                    if self.busy == Some(found.slot) {
                        return Ok(false);
                    }
                    self.visited.push(found.slot);
                    *future = self
                        .future
                        .iter()
                        .find(|(slot, _)| *slot == found.slot)
                        .map(|(_, generation)| *generation);
                    Ok(true)
                },
            )
        }

        fn take(&mut self) -> Vec<u64> {
            std::mem::take(&mut self.visited)
        }
    }

    fn succeeded(slots: impl Iterator<Item = u64>) -> Vec<u64> {
        slots.filter(|slot| slot % 10 != 0).collect()
    }

    #[test]
    fn solana_watch_reads_the_newest_transactions_first_and_each_once() {
        let mut history = History::new(200);
        let mut cursor = Cursor::default();
        assert!(history.scan(&mut cursor, 1).unwrap().is_none());
        // One page from the head and one of the older history.
        assert_eq!(history.take(), succeeded((73..=200).rev()));
        history.head = 210;
        history.scan(&mut cursor, 1).unwrap();
        assert_eq!(
            history.take(),
            succeeded((201..=210).rev().chain((9..=72).rev()))
        );
        history.scan(&mut cursor, 9).unwrap();
        assert_eq!(history.take(), succeeded((1..=8).rev()));
        assert!(cursor.older.is_none());
        history.reads = 0;
        history.scan(&mut cursor, 9).unwrap();
        assert_eq!((history.take(), history.reads), (Vec::new(), 1));
    }

    #[test]
    fn solana_watch_closes_the_gap_after_many_new_transactions() {
        let mut history = History::new(5);
        let mut cursor = Cursor::default();
        history.scan(&mut cursor, 1).unwrap();
        assert_eq!(history.take(), [5, 4, 3, 2, 1]);
        history.head = 150;
        history.scan(&mut cursor, 1).unwrap();
        assert_eq!(history.take(), succeeded((87..=150).rev()));
        // Newer ones wait until the scan has met the inspected ones.
        history.head = 160;
        history.scan(&mut cursor, 9).unwrap();
        assert_eq!(history.take(), succeeded((6..=86).rev()));
        history.scan(&mut cursor, 9).unwrap();
        assert_eq!(history.take(), succeeded((151..=160).rev()));
    }

    #[test]
    fn solana_watch_holds_a_busy_transaction_and_returns_to_a_deferred_one() {
        let mut history = History::new(9);
        let mut cursor = Cursor::default();
        history.busy = Some(7);
        history.scan(&mut cursor, 9).unwrap();
        assert_eq!(history.take(), [9, 8]);
        history.busy = None;
        history.future = vec![(7, 3), (9, 3)];
        history.scan(&mut cursor, 9).unwrap();
        assert_eq!(history.take(), [7, 6, 5, 4, 3, 2, 1]);
        cursor.retry_deferred(2);
        history.scan(&mut cursor, 9).unwrap();
        assert_eq!(history.take(), Vec::<u64>::new());
        history.future.clear();
        cursor.retry_deferred(3);
        history.scan(&mut cursor, 9).unwrap();
        assert_eq!(history.take(), [7, 6, 5, 4, 3, 2, 1]);
        // The newest transaction itself can wait too.
        history.head = 11;
        history.future = vec![(11, 4)];
        history.scan(&mut cursor, 9).unwrap();
        assert_eq!(history.take(), [11]);
        cursor.retry_deferred(4);
        history.scan(&mut cursor, 9).unwrap();
        assert_eq!(history.take().first(), Some(&11));
    }

    #[test]
    fn solana_watch_holds_older_history_but_reports_a_failed_head() {
        let mut cursor = Cursor::default();
        let refused = || eyre::Report::new(InvalidWatchData("refused"));
        assert!(
            cursor
                .scan(|| true, |_, _| Err(refused()), |_, _| Ok(true))
                .is_err()
        );
        cursor.older = Some(Position {
            slot: 1,
            signature: None,
        });
        let mut pages = 0;
        let held = cursor
            .scan(
                || true,
                |_, _| {
                    pages += 1;
                    if pages == 1 {
                        Ok(Vec::new())
                    } else {
                        Err(refused())
                    }
                },
                |_, _| Ok(true),
            )
            .unwrap();
        assert!(held.is_some());
        assert!(cursor.older.is_some());
        let malformed = cursor.scan(
            || true,
            |_, _| {
                Ok(vec![SolanaSignature {
                    signature: "1".into(),
                    slot: 1,
                    failed: false,
                }])
            },
            |_, _| Ok(true),
        );
        assert!(malformed.is_err());
    }

    #[test]
    fn solana_watch_takes_only_certificates_for_its_own_bridge() {
        let deployment = SccpSolanaDeploymentV1 {
            program: [1; 32],
            program_hash: [2; 32],
            bridge: [3; 32],
        };
        let submit = |program: u8, bridge: u8, tag: u8| SolanaInstruction {
            program: [program; 32],
            accounts: vec![[9; 32], [bridge; 32]],
            data: [&[tag][..], &[5; 116], &[6; 221], &[7; 96], &[8; 288]].concat(),
        };
        let instructions = [
            submit(1, 3, 4),
            submit(2, 3, 4),
            submit(1, 2, 4),
            submit(1, 3, 5),
        ];
        let found: Vec<_> = certificates(&instructions, &deployment).collect();
        assert_eq!(
            found,
            [SubmitSccpForgeryEvidenceV1 {
                qc: [5; 116],
                header: [6; 221],
                aggregate_signature: [7; 96],
                anchor: None,
            }]
        );
    }

    /// A node that holds `transactions` of a bridge: version and JSON, the newest first. Like
    /// Solana's, it refuses a transaction of a later version than the client asks for.
    fn node(transactions: Vec<(u64, String)>) -> SolanaClient {
        use std::io::{BufRead as _, BufReader, Read as _, Write as _};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("port");
        let url = format!("http://{}", listener.local_addr().expect("address"));
        let answer = move |request: &norito::json::Value| {
            let params = &request["params"];
            let count = transactions.len();
            // The newest transaction has the highest number, the oldest number 1.
            let number = |text: &str| {
                (1..=count)
                    .find(|at| signature(u64::try_from(*at).unwrap()) == text)
                    .expect("known signature")
            };
            match request["method"].as_str().expect("method") {
                "getSignaturesForAddress" => {
                    let place = |name: &str| params[1][name].as_str().map(number);
                    let listed: Vec<_> = (place("until").unwrap_or(0) + 1
                        ..place("before").unwrap_or(count + 1))
                        .rev()
                        .map(|at| {
                            let signature = signature(u64::try_from(at).unwrap());
                            format!(r#"{{"signature":"{signature}","slot":{at},"err":null}}"#)
                        })
                        .collect();
                    format!(r#""result":[{}]"#, listed.join(","))
                }
                "getTransaction" => {
                    let at = number(params[0].as_str().expect("signature"));
                    let (version, transaction) = &transactions[count - at];
                    if params[1]["maxSupportedTransactionVersion"].as_u64() < Some(*version) {
                        r#""error":{"code":-32015,"message":"unsupported version"}"#.to_owned()
                    } else {
                        format!(r#""result":{transaction}"#)
                    }
                }
                other => panic!("unexpected {other}"),
            }
        };
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut reader = BufReader::new(stream.expect("connection"));
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).expect("header") <= 2 {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().expect("length");
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).expect("body");
                let body = String::from_utf8(body).expect("text");
                let request = norito::json::parse_value(&body).expect("JSON");
                let id = request["id"].as_u64().expect("id");
                let body = format!(r#"{{"jsonrpc":"2.0","id":{id},{}}}"#, answer(&request));
                write!(
                    reader.get_mut(),
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                )
                .expect("answer");
            }
        });
        let mut config = SccpLightClientKeeper::default();
        config.endpoints.solana_testnet = vec![url.parse().expect("URL")];
        SolanaClient::new(
            HttpTransport::from_keeper_config(&config, HttpEndpointKind::SolanaTestnet, 0)
                .expect("transport"),
        )
    }

    /// Anyone can name the bridge in a transaction of version 1, or of one that this node does not
    /// know yet. Neither hides an older certificate.
    #[test]
    fn solana_watch_reads_past_transactions_of_other_versions() {
        let deployment = SccpSolanaDeploymentV1 {
            program: [1; 32],
            program_hash: [2; 32],
            bridge: [3; 32],
        };
        let transaction = |version: u64, slot: u64, program: u8, qc: u8| {
            let data = [&[4][..], &[qc; 116], &[6; 221], &[7; 96], &[8; 288]].concat();
            let [payer, bridge, program] = [9, 3, program].map(|key| base58::encode(&[key; 32]));
            let data = base58::encode(&data);
            let text = format!(
                r#"{{"slot":{slot},"version":{version},
                    "transaction":{{"message":{{"accountKeys":["{payer}","{bridge}","{program}"],
                        "instructions":[{{"programIdIndex":2,"accounts":[0,1],"data":"{data}"}}]}}}},
                    "meta":{{"err":null,"innerInstructions":[]}}}}"#
            );
            (version, text)
        };
        let client = node(vec![
            (2, r#"{"slot":5,"version":2,"transaction":[]}"#.to_owned()),
            transaction(1, 4, 5, 40), // Names the bridge, but calls another program.
            transaction(1, 3, 1, 30),
            (
                7,
                r#"{"slot":2,"version":7,"transaction":"new"}"#.to_owned(),
            ),
            transaction(0, 1, 1, 10),
        ]);
        let stop = AtomicBool::new(false);
        let control = SccpNativeReadControl {
            stop: &stop,
            deadline: Instant::now() + std::time::Duration::from_secs(60),
        };
        let mut cursor = Cursor::default();
        let mut poll = || {
            let mut found = Vec::new();
            let held = follow(&client, &deployment, &mut cursor, control, |evidence, _| {
                found.push(evidence.qc[0]);
                Ok(true)
            });
            assert!(held.expect("scan").is_none());
            found
        };
        assert_eq!(poll(), [30, 10]);
        assert_eq!(poll(), Vec::<u8>::new(), "each transaction is read once");
    }
}
