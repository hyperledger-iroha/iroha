//! The certificates that a route of the Solana program has accepted, for the forgery watch
//! (`specs/sccp.md` §4.13.6).
//!
//! The program takes certificates and buffers only as instructions of the transaction itself, never
//! from another program. So every certificate that it accepted can be read again from the ledger,
//! whether it came in one transaction or in the pieces of a buffer.

use iroha_sccp::solana::address;
use norito::json::{Map, Value};

use super::{SolanaClient, wallet::object};
use crate::http::{
    RpcError, expect_object, invalid_response, optional, required, required_array, required_str,
};

/// The first signature of a transaction, which is its id.
pub type SolanaTransactionId = [u8; 64];

/// Transactions of one history page.
pub const HISTORY_PAGE: usize = 32;
/// Most pages and earlier transactions together that are read for the pieces of one buffer. The
/// wallet writes two.
const BUFFER_READS: usize = 64;
/// Longest instruction that is read, above the size of any transaction.
const INSTRUCTION_BYTES: usize = 4096;
/// Accounts that one transaction can name.
const ACCOUNTS: usize = 256;

/// First byte of the instructions that matter here.
mod tag {
    pub(super) const INIT: u8 = 0;
    pub(super) const SUBMIT: u8 = 1;
    pub(super) const WRITE_BUFFER: u8 = 7;
    pub(super) const CLOSE_BUFFER: u8 = 8;
    pub(super) const RUN_BUFFER: u8 = 9;
}

/// Bytes of the `QC_FIXED`, the finality header and the aggregate signature.
const PARTS: [usize; 3] = [116, 221, 96];
/// The start of an instruction up to the end of the signature.
const PREFIX: usize = 1 + PARTS[0] + PARTS[1] + PARTS[2];

/// One finalized transaction in the history of an account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SolanaEntryV1 {
    /// Its id.
    pub id: SolanaTransactionId,
    /// The slot that holds it.
    pub slot: u64,
    /// Whether it succeeded. A failed one changed nothing.
    pub succeeded: bool,
}

/// A certificate as the program took it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SolanaCertificateV1 {
    /// `QC_FIXED`.
    pub qc: [u8; PARTS[0]],
    /// The finality header.
    pub header: [u8; PARTS[1]],
    /// The compressed aggregate signature.
    pub signature: [u8; PARTS[2]],
}

impl SolanaCertificateV1 {
    fn read(instruction: &[u8]) -> Option<Self> {
        let (qc, rest) = instruction.get(1..)?.split_first_chunk()?;
        let (header, rest) = rest.split_first_chunk()?;
        Some(Self {
            qc: *qc,
            header: *header,
            signature: *rest.first_chunk()?,
        })
    }
}

/// What one transaction did to a route.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SolanaRouteActionsV1 {
    /// The certificates in it.
    pub certificates: Vec<SolanaCertificateV1>,
    /// Whether it created the route. The route has no earlier transaction.
    pub opened: bool,
    /// Whether a buffer was not read to its end: it had more pieces than this reader follows, or
    /// the endpoint showed no write of some bytes. The transaction may then hold a certificate that
    /// is not in `certificates`, or another one than there.
    pub unread: bool,
}

/// An instruction of the transaction itself.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Call {
    program: [u8; 32],
    accounts: Vec<[u8; 32]>,
    data: Vec<u8>,
}

impl SolanaClient {
    /// `getSignaturesForAddress`: up to [`HISTORY_PAGE`] finalized transactions that name
    /// `address`, newest first, from the one before `before` or from the newest.
    ///
    /// An empty page says little: an endpoint without older blocks also answers with one.
    ///
    /// # Errors
    /// Any [`RpcError`].
    pub fn history(
        &self,
        address: &[u8; 32],
        before: Option<&SolanaTransactionId>,
    ) -> Result<Vec<SolanaEntryV1>, RpcError> {
        let mut fields = vec![
            ("commitment", Value::from("finalized")),
            ("limit", Value::from(HISTORY_PAGE as u64)),
        ];
        fields.extend(before.map(|id| ("before", Value::from(address::encode(id)))));
        let params = vec![Value::from(address::encode(address)), object(&fields)];
        self.transport
            .json_rpc_then("getSignaturesForAddress", params, |answer| {
                history_answer(&answer)
            })
    }

    /// `getTransaction`: the instructions of a finalized transaction.
    fn calls(&self, id: &SolanaTransactionId) -> Result<Vec<Call>, RpcError> {
        let id = address::encode(id);
        let config = object(&[
            ("encoding", Value::from("json")),
            ("commitment", Value::from("finalized")),
            // Without it an endpoint refuses transactions of newer versions. Their JSON has the
            // same fields.
            (
                "maxSupportedTransactionVersion",
                Value::from(u64::from(u8::MAX)),
            ),
        ]);
        self.transport.json_rpc_then(
            "getTransaction",
            vec![Value::from(id.as_str()), config],
            |answer| calls_answer(&answer, &id),
        )
    }

    /// What the successful transaction `id` did to `route` of `program`.
    ///
    /// # Errors
    /// Any [`RpcError`], also while the endpoint does not have the transaction.
    pub fn route_actions(
        &self,
        program: &[u8; 32],
        route: &[u8; 32],
        id: &SolanaTransactionId,
    ) -> Result<SolanaRouteActionsV1, RpcError> {
        read_actions(self, program, route, id)
    }
}

/// The two reads that [`read_actions`] needs.
trait Ledger {
    fn page(
        &self,
        address: &[u8; 32],
        before: &SolanaTransactionId,
    ) -> Result<Vec<SolanaEntryV1>, RpcError>;
    fn transaction(&self, id: &SolanaTransactionId) -> Result<Vec<Call>, RpcError>;
}

impl Ledger for SolanaClient {
    fn page(
        &self,
        address: &[u8; 32],
        before: &SolanaTransactionId,
    ) -> Result<Vec<SolanaEntryV1>, RpcError> {
        self.history(address, Some(before))
    }

    fn transaction(&self, id: &SolanaTransactionId) -> Result<Vec<Call>, RpcError> {
        self.calls(id)
    }
}

fn read_actions(
    ledger: &impl Ledger,
    program: &[u8; 32],
    route: &[u8; 32],
    id: &SolanaTransactionId,
) -> Result<SolanaRouteActionsV1, RpcError> {
    let calls = ledger.transaction(id)?;
    let mut actions = SolanaRouteActionsV1::default();
    for (at, call) in calls.iter().enumerate() {
        if call.program != *program {
            continue;
        }
        let stored;
        let instruction = match (call.data.first(), call.accounts.as_slice()) {
            // The instruction in the buffer names a payer and then the route.
            (Some(&tag::RUN_BUFFER), [_, buffer, _, named, ..]) if named == route => {
                let content = read_buffer(ledger, program, buffer, id, &calls[..at])?;
                // Bytes that nothing wrote are zero. But an endpoint without older blocks shows no
                // write of them either, so a certificate with such bytes is a guess.
                actions.unread |=
                    !content.known[0] || (content.bytes[0] == tag::SUBMIT && !content.complete());
                if !content.known[0] {
                    continue;
                }
                stored = content.bytes;
                stored.as_slice()
            }
            (Some(_), [_, named, ..]) if named == route => call.data.as_slice(),
            _ => continue,
        };
        match instruction.first() {
            Some(&tag::INIT) => actions.opened = true,
            Some(&tag::SUBMIT) => actions
                .certificates
                .extend(SolanaCertificateV1::read(instruction)),
            _ => {}
        }
    }
    Ok(actions)
}

/// The start of what `buffer` held when the transaction `id` ran it after its own `earlier`
/// instructions, as far as [`BUFFER_READS`] and the endpoint show it.
fn read_buffer(
    ledger: &impl Ledger,
    program: &[u8; 32],
    buffer: &[u8; 32],
    id: &SolanaTransactionId,
    earlier: &[Call],
) -> Result<Content, RpcError> {
    let mut content = Content::default();
    content.go_back(program, buffer, earlier);
    let mut before = *id;
    let mut left = BUFFER_READS;
    while !content.complete() && left > 0 {
        left -= 1;
        let page = ledger.page(buffer, &before)?;
        let Some(oldest) = page.last() else {
            break;
        };
        before = oldest.id;
        for entry in page.iter().filter(|entry| entry.succeeded) {
            if content.complete() || left == 0 {
                break;
            }
            left -= 1;
            content.go_back(program, buffer, &ledger.transaction(&entry.id)?);
        }
    }
    Ok(content)
}

/// The start of a buffer, read from its newest write to its oldest. The first write that is met for
/// a byte is the one that counts.
struct Content {
    bytes: [u8; PREFIX],
    known: [bool; PREFIX],
}

impl Default for Content {
    fn default() -> Self {
        Self {
            bytes: [0; PREFIX],
            known: [false; PREFIX],
        }
    }
}

impl Content {
    fn complete(&self) -> bool {
        self.known.iter().all(|known| *known)
    }

    /// Take in the calls that ran before everything seen so far.
    fn go_back(&mut self, program: &[u8; 32], buffer: &[u8; 32], calls: &[Call]) {
        for call in calls.iter().rev() {
            if call.program != *program || call.accounts.get(1) != Some(buffer) {
                continue;
            }
            match call.data.as_slice() {
                // Number and total length, then where the bytes go.
                [tag::WRITE_BUFFER, _, _, _, high, low, bytes @ ..] => {
                    let start = usize::from(u16::from_be_bytes([*high, *low]));
                    for (at, byte) in (start..PREFIX).zip(bytes) {
                        if !self.known[at] {
                            self.known[at] = true;
                            self.bytes[at] = *byte;
                        }
                    }
                }
                // The next write starts with zeros.
                [tag::CLOSE_BUFFER, ..] => self.known = [true; PREFIX],
                _ => {}
            }
        }
    }
}

fn history_answer(answer: &Value) -> Result<Vec<SolanaEntryV1>, RpcError> {
    const WHAT: &str = "getSignaturesForAddress";
    let rows = answer
        .as_array()
        .filter(|rows| rows.len() <= HISTORY_PAGE)
        .ok_or_else(|| invalid_response("getSignaturesForAddress is no page"))?;
    let entries = rows
        .iter()
        .map(|row| {
            let row = expect_object(row, WHAT)?;
            if !row.contains_key("err") {
                return Err(invalid_response("getSignaturesForAddress lacks `err`"));
            }
            Ok(SolanaEntryV1 {
                id: transaction_id(required_str(row, "signature", WHAT)?)?,
                slot: required(row, "slot", WHAT)?
                    .as_u64()
                    .ok_or_else(|| invalid_response("getSignaturesForAddress.slot is no number"))?,
                succeeded: optional(row, "err").is_none(),
            })
        })
        .collect::<Result<Vec<_>, RpcError>>()?;
    if entries.windows(2).any(|pair| pair[0].slot < pair[1].slot) {
        return Err(invalid_response(
            "getSignaturesForAddress is not newest first",
        ));
    }
    Ok(entries)
}

fn transaction_id(text: &str) -> Result<SolanaTransactionId, RpcError> {
    address::decode_bytes(text, 64)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| invalid_response("a transaction id is no signature"))
}

fn calls_answer(answer: &Value, id: &str) -> Result<Vec<Call>, RpcError> {
    const WHAT: &str = "getTransaction";
    if answer.is_null() {
        return Err(invalid_response("the endpoint does not have a transaction"));
    }
    let answer = expect_object(answer, WHAT)?;
    let transaction = expect_object(required(answer, "transaction", WHAT)?, WHAT)?;
    let signatures = required_array(transaction, "signatures", WHAT)?;
    if signatures.first().and_then(Value::as_str) != Some(id) {
        return Err(invalid_response("getTransaction names another transaction"));
    }
    let message = expect_object(required(transaction, "message", WHAT)?, WHAT)?;
    let mut keys = Vec::new();
    addresses(message, "accountKeys", &mut keys)?;
    // Accounts from lookup tables follow, the writable ones first.
    let meta = expect_object(required(answer, "meta", WHAT)?, WHAT)?;
    if let Some(loaded) = optional(meta, "loadedAddresses") {
        let loaded = expect_object(loaded, WHAT)?;
        addresses(loaded, "writable", &mut keys)?;
        addresses(loaded, "readonly", &mut keys)?;
    }
    required_array(message, "instructions", WHAT)?
        .iter()
        .map(|instruction| call(expect_object(instruction, WHAT)?, &keys))
        .collect()
}

fn addresses(map: &Map, name: &str, keys: &mut Vec<[u8; 32]>) -> Result<(), RpcError> {
    for value in required_array(map, name, "getTransaction")? {
        let key = value
            .as_str()
            .and_then(address::decode)
            .filter(|_| keys.len() < ACCOUNTS)
            .ok_or_else(|| invalid_response("getTransaction has a wrong account list"))?;
        keys.push(key);
    }
    Ok(())
}

fn call(instruction: &Map, keys: &[[u8; 32]]) -> Result<Call, RpcError> {
    const WHAT: &str = "getTransaction";
    let key = |index: &Value| {
        index
            .as_u64()
            .and_then(|index| keys.get(usize::try_from(index).ok()?))
            .copied()
            .ok_or_else(|| invalid_response("getTransaction names a missing account"))
    };
    Ok(Call {
        program: key(required(instruction, "programIdIndex", WHAT)?)?,
        accounts: required_array(instruction, "accounts", WHAT)?
            .iter()
            .map(key)
            .collect::<Result<_, _>>()?,
        data: address::decode_bytes(required_str(instruction, "data", WHAT)?, INSTRUCTION_BYTES)
            .ok_or_else(|| invalid_response("getTransaction has wrong instruction data"))?,
    })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    const RECORDED: &str = include_str!("../../../../fixtures/sccp/rpc/solana/history_v1.json");
    const PROGRAM: [u8; 32] = [1; 32];
    const ROUTE: [u8; 32] = [2; 32];
    const BUFFER: [u8; 32] = [3; 32];

    /// A ledger from its transactions, newest first.
    struct Listed {
        transactions: Vec<(SolanaTransactionId, bool, Vec<Call>)>,
        read: Cell<usize>,
    }

    impl Listed {
        fn new(transactions: Vec<(bool, Vec<Call>)>) -> Self {
            let transactions = transactions
                .into_iter()
                .enumerate()
                .map(|(at, (succeeded, calls))| (id(at), succeeded, calls));
            Self {
                transactions: transactions.collect(),
                read: Cell::new(0),
            }
        }
    }

    impl Ledger for Listed {
        fn page(
            &self,
            address: &[u8; 32],
            before: &SolanaTransactionId,
        ) -> Result<Vec<SolanaEntryV1>, RpcError> {
            let later = |(id, _, _): &&(SolanaTransactionId, bool, Vec<Call>)| id != before;
            Ok(self
                .transactions
                .iter()
                .skip_while(later)
                .skip(1)
                .filter(|(_, _, calls)| calls.iter().any(|call| call.accounts.contains(address)))
                .take(HISTORY_PAGE)
                .map(|(id, succeeded, _)| SolanaEntryV1 {
                    id: *id,
                    slot: 7,
                    succeeded: *succeeded,
                })
                .collect())
        }

        fn transaction(&self, id: &SolanaTransactionId) -> Result<Vec<Call>, RpcError> {
            self.read.set(self.read.get() + 1);
            self.transactions
                .iter()
                .find(|(known, _, _)| known == id)
                .map(|(_, _, calls)| calls.clone())
                .ok_or_else(|| invalid_response("no such transaction"))
        }
    }

    fn id(at: usize) -> SolanaTransactionId {
        let mut id = [9; 64];
        id[..8].copy_from_slice(&(at as u64).to_be_bytes());
        id
    }

    fn certificate() -> SolanaCertificateV1 {
        SolanaCertificateV1 {
            qc: [4; 116],
            header: [5; 221],
            signature: [6; 96],
        }
    }

    /// The instruction that submits [`certificate`], with hints and keys after it.
    fn submission() -> Vec<u8> {
        let SolanaCertificateV1 {
            qc,
            header,
            signature,
        } = certificate();
        let mut bytes = vec![tag::SUBMIT];
        bytes.extend([&qc[..], &header, &signature, &[7; 600]].concat());
        bytes
    }

    fn call(accounts: &[[u8; 32]], data: Vec<u8>) -> Call {
        Call {
            program: PROGRAM,
            accounts: accounts.to_vec(),
            data,
        }
    }

    fn write(at: u16, bytes: &[u8]) -> Call {
        let mut data = vec![tag::WRITE_BUFFER, 0, 4, 0];
        data.extend(at.to_be_bytes());
        data.extend(bytes);
        call(&[[8; 32], BUFFER, [0; 32]], data)
    }

    fn close() -> Call {
        call(&[[8; 32], BUFFER], vec![tag::CLOSE_BUFFER, 0])
    }

    fn run() -> Call {
        call(
            &[[8; 32], BUFFER, [8; 32], ROUTE, [0; 32]],
            vec![tag::RUN_BUFFER, 0],
        )
    }

    fn actions(ledger: &Listed) -> SolanaRouteActionsV1 {
        read_actions(ledger, &PROGRAM, &ROUTE, &id(0)).expect("the ledger has it")
    }

    #[test]
    fn pieces_of_a_buffer_give_the_certificate() {
        let bytes = submission();
        let (first, second) = bytes.split_at(300);
        for ledger in [
            // In one transaction, in two, and in one after the other in reverse order.
            vec![(true, vec![write(0, first), write(300, second), run()])],
            vec![
                (true, vec![write(300, second), run()]),
                (true, vec![write(0, first)]),
            ],
            vec![
                (true, vec![run()]),
                (true, vec![write(0, first)]),
                (true, vec![write(300, second)]),
            ],
        ] {
            assert_eq!(
                actions(&Listed::new(ledger)),
                SolanaRouteActionsV1 {
                    certificates: vec![certificate()],
                    ..SolanaRouteActionsV1::default()
                }
            );
        }
    }

    #[test]
    fn the_newest_write_counts() {
        let bytes = submission();
        let ledger = Listed::new(vec![
            // Neither a write after the run nor a failed one matters.
            (true, vec![run(), write(0, &[0; 200])]),
            (false, vec![write(0, &[0; 200])]),
            (true, vec![write(100, &bytes[100..])]),
            (true, vec![write(50, &[0; 100])]),
            (true, vec![write(0, &bytes[..100])]),
        ]);
        let expected = |zeros: std::ops::Range<usize>| {
            let mut bytes = bytes.clone();
            bytes[zeros].fill(0);
            SolanaCertificateV1::read(&bytes)
                .into_iter()
                .collect::<Vec<_>>()
        };
        // The zeros replaced bytes 50 to 149, and a later write replaced the last 50 of them.
        assert_eq!(actions(&ledger).certificates, expected(50..100));
    }

    #[test]
    fn bytes_without_a_write_are_zero_and_reported() {
        let mut bytes = submission();
        bytes[200..210].fill(0);
        let parts = [write(0, &bytes[..200]), write(210, &bytes[210..])];
        for (before, unread) in [
            // The endpoint may have no older blocks.
            (vec![], true),
            // The buffer was closed before, so it began with zeros.
            (
                vec![(true, vec![close()]), (true, vec![write(0, &[1; 400])])],
                false,
            ),
        ] {
            let mut ledger = vec![(true, vec![run()]), (true, parts.to_vec())];
            ledger.extend(before);
            assert_eq!(
                actions(&Listed::new(ledger)),
                SolanaRouteActionsV1 {
                    certificates: SolanaCertificateV1::read(&bytes).into_iter().collect(),
                    unread,
                    ..SolanaRouteActionsV1::default()
                }
            );
        }
    }

    #[test]
    fn a_buffer_without_its_first_write_opens_nothing() {
        // The instruction that opens a route starts with a zero as well.
        assert_eq!(tag::INIT, 0);
        let ledger = Listed::new(vec![(true, vec![write(1, &[1; 400]), run()])]);
        assert_eq!(
            actions(&ledger),
            SolanaRouteActionsV1 {
                unread: true,
                ..SolanaRouteActionsV1::default()
            }
        );
    }

    #[test]
    fn the_rest_of_another_instruction_does_not_matter() {
        let ledger = Listed::new(vec![(true, vec![write(0, &[2; 40]), run()])]);
        assert_eq!(actions(&ledger), SolanaRouteActionsV1::default());
    }

    #[test]
    fn a_buffer_with_too_many_pieces_is_reported() {
        let mut ledger = vec![(true, vec![run()])];
        ledger.extend(vec![
            (true, vec![write(0, &[tag::SUBMIT])]);
            2 * BUFFER_READS
        ]);
        let ledger = Listed::new(ledger);
        assert!(actions(&ledger).unread);
        // The transaction itself, and two pages beside the pieces.
        assert_eq!(ledger.read.get(), 1 + BUFFER_READS - 2);
    }

    #[test]
    fn an_endpoint_that_repeats_a_page_does_not_hold_the_reader() {
        struct Repeating(Cell<usize>);
        impl Ledger for Repeating {
            fn page(
                &self,
                _: &[u8; 32],
                _: &SolanaTransactionId,
            ) -> Result<Vec<SolanaEntryV1>, RpcError> {
                self.0.set(self.0.get() + 1);
                Ok(vec![SolanaEntryV1 {
                    id: id(1),
                    slot: 7,
                    succeeded: false,
                }])
            }
            fn transaction(&self, _: &SolanaTransactionId) -> Result<Vec<Call>, RpcError> {
                Ok(vec![run()])
            }
        }
        let ledger = Repeating(Cell::new(0));
        let actions = read_actions(&ledger, &PROGRAM, &ROUTE, &id(0)).expect("it answers");
        assert!(actions.unread);
        assert_eq!(ledger.0.get(), BUFFER_READS);
    }

    #[test]
    fn other_programs_and_routes_are_ignored() {
        let mut other = call(&[[8; 32], ROUTE], submission());
        other.program = [7; 32];
        let ledger = Listed::new(vec![(
            true,
            vec![
                other,
                call(&[[8; 32], [7; 32]], submission()),
                call(&[[8; 32], ROUTE], submission()[..PREFIX - 1].to_vec()),
                call(&[[8; 32], ROUTE], Vec::new()),
            ],
        )]);
        assert_eq!(actions(&ledger), SolanaRouteActionsV1::default());
    }

    /// The answers of a validator that ran the program (`fixtures/sccp/rpc/solana/README.md`).
    struct Recorded(Value);

    impl Recorded {
        fn new() -> Self {
            Self(norito::json::parse_value(RECORDED).expect("the fixture is JSON"))
        }

        fn address(&self, name: &str) -> [u8; 32] {
            address::decode(self.0[name].as_str().expect("text")).expect("an address")
        }

        fn history(&self, name: &str) -> Vec<SolanaEntryV1> {
            history_answer(&self.0["history"][name]).expect("a page")
        }
    }

    impl Ledger for Recorded {
        fn page(
            &self,
            address: &[u8; 32],
            before: &SolanaTransactionId,
        ) -> Result<Vec<SolanaEntryV1>, RpcError> {
            assert_eq!(*address, self.address("buffer"));
            // The buffer's page also has transactions that are newer than the one asked about.
            let newer = |entry: &SolanaEntryV1| entry.id != *before;
            let page = self.history("buffer").into_iter();
            Ok(page.skip_while(newer).skip(1).collect())
        }

        fn transaction(&self, id: &SolanaTransactionId) -> Result<Vec<Call>, RpcError> {
            let id = address::encode(id);
            calls_answer(&self.0["transactions"][id.as_str()], &id)
        }
    }

    #[test]
    fn every_certificate_of_a_real_run_is_found() {
        let ledger = Recorded::new();
        let (program, route) = (ledger.address("program"), ledger.address("route"));
        let history = ledger.history("route");
        let mut found = Vec::new();
        for (at, entry) in history.iter().enumerate() {
            let actions = read_actions(&ledger, &program, &route, &entry.id).expect("it is there");
            assert_eq!(actions.opened, at + 1 == history.len());
            assert!(!actions.unread);
            found.extend(actions.certificates);
        }
        // The program also logged each of them.
        let hex = |bytes: &[u8]| hex::encode(bytes);
        let logged = ledger.0["certificates"].as_array().expect("a list");
        assert_eq!(found.len(), logged.len());
        for (found, logged) in found.iter().zip(logged) {
            assert_eq!(logged["qc"].as_str(), Some(hex(&found.qc).as_str()));
            assert_eq!(logged["header"].as_str(), Some(hex(&found.header).as_str()));
            assert_eq!(
                logged["signature"].as_str(),
                Some(hex(&found.signature).as_str())
            );
        }
    }

    #[test]
    fn malformed_answers_are_errors() {
        let json = |text: &str| norito::json::parse_value(text).expect("JSON");
        let id = address::encode(&[9; 64]);
        let row = |slot: u64| format!(r#"{{"signature":"{id}","slot":{slot},"err":null}}"#);
        assert_eq!(history_answer(&json("[]")).expect("a page"), []);
        assert!(history_answer(&json(&format!("[{},{}]", row(8), row(8)))).is_ok());
        for text in [
            "null".to_owned(),
            "[null]".to_owned(),
            format!("[{},{}]", row(7), row(8)),
            format!(r#"[{{"signature":"{id}","slot":7}}]"#),
            r#"[{"signature":"11","slot":7,"err":null}]"#.to_owned(),
            format!("[{}]", vec![row(7); HISTORY_PAGE + 1].join(",")),
        ] {
            assert!(history_answer(&json(&text)).is_err(), "{text}");
        }

        let key = address::encode(&[1; 32]);
        let transaction = |id: &str, program: u64, data: &str| {
            json(&format!(
                r#"{{"meta":{{"loadedAddresses":{{"writable":["{key}"],"readonly":[]}}}},
                "transaction":{{"signatures":["{id}"],"message":{{"accountKeys":["{key}"],
                "instructions":[{{"programIdIndex":{program},"accounts":[1],"data":"{data}"}}]}}}}}}"#
            ))
        };
        let calls = calls_answer(&transaction(&id, 0, "2g"), &id).expect("calls");
        assert_eq!(calls, [call(&[[1; 32]], vec![0x61])]);
        for answer in [
            Value::Null,
            transaction("11", 0, "2g"),
            transaction(&id, 2, "2g"),
            transaction(&id, 0, "0"),
        ] {
            assert!(calls_answer(&answer, &id).is_err());
        }
    }
}
