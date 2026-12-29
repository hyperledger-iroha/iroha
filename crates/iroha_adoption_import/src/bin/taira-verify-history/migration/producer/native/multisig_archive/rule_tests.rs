//! The rule over synthetic proposals in the frames of the old release, and over the captured
//! States. The account and its two signers are a complete old registration.
use super::*;
use norito::{
    derive::{JsonDeserialize, JsonSerialize},
    json::Value,
};
use std::path::Path;

const CUT: u64 = DONOR_TIME + 10;
const FINALIZED: u32 = 0;
const CANCELED: u32 = 1;
const EXPIRED: u32 = 2;
const EXECUTED: u32 = 0;
const NOT_EXECUTED: u32 = 1;

fn pack(parts: &[&[u8]]) -> Vec<u8> {
    let _layout = norito::core::WireLayoutGuard::enter(WireLayout::Compact);
    let mut out = Vec::new();
    for part in parts {
        norito::core::write_len_header_to_vec(&mut out, part.len() as u64);
        out.extend_from_slice(part);
    }
    out
}

fn wrap<T: norito::NoritoSerialize>(bare: &[u8]) -> Vec<u8> {
    norito::core::frame_bare_with_header_flags::<T>(bare, WireLayout::Compact.code()).unwrap()
}

fn network() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
        Hash::from_marked_bytes(TAIRA_NETWORK_ID_V1).unwrap(),
    ))
}

/// The State of one multisig account under the old release.
#[derive(Clone)]
struct Source {
    rows: Rows,
    addresses: BTreeMap<String, String>,
    controller: AccountController,
    owner: Vec<u8>,
}

/// What a test may change in one proposal.
#[derive(Clone)]
struct Case {
    nonce: u8,
    body: Vec<u8>,
    hash: Hash,
    entry: Hash,
    height: u64,
}

fn case(nonce: u8) -> Case {
    let body = vec![1, nonce];
    Case {
        nonce,
        hash: Hash::new(&body),
        body,
        entry: Hash::new([7, nonce]),
        height: 100 + u64::from(nonce),
    }
}

impl Source {
    fn new() -> Self {
        Self::registered(super::super::multisig_registry::sample())
    }

    /// The account with other signers, each with its seed and its weight, or another quorum.
    /// In the old release that is another account.
    fn of(signers: &[(u8, u8)], quorum: u16) -> Self {
        Self::registered(super::super::multisig_registry::sample_of(signers, quorum))
    }

    /// The first signer stays, and another one takes the place of the second.
    fn with_another_signer() -> Self {
        Self::of(&[(3, 2), (9, 1)], 3)
    }

    fn registered(
        (rows, addresses, controller): (Rows, BTreeMap<String, String>, AccountController),
    ) -> Self {
        let mut owner = Vec::new();
        norito::codec::encode_adaptive_into(&controller, &mut owner).unwrap();
        Self {
            rows,
            addresses,
            controller,
            owner,
        }
    }

    fn account(&self) -> Hash {
        Hash::new(&self.owner)
    }

    fn names(&self, nonce: u8) -> (Hash, Hash) {
        let nonce = Nonce([nonce; 32]);
        let mapped = self.controller.account_id().unwrap();
        (
            occurrence(network(), self.controller.clone(), nonce).unwrap(),
            occurrence(network(), mapped, nonce).unwrap(),
        )
    }

    fn original(&self, nonce: u8) -> Hash {
        self.names(nonce).0
    }

    /// What a proposal of this account must reserve: both names and the instruction hash.
    fn slot(&self, case: &Case) -> (Hash, (Hash, Hash)) {
        let (original, mapped) = self.names(case.nonce);
        (original, (mapped, case.hash))
    }

    /// The path of the registration in the old release.
    fn registration(&self) -> StatePath {
        format!("multisig/account/{}", self.account())
            .parse()
            .unwrap()
    }

    fn put(&mut self, store: &str, suffix: &str, value: Vec<u8>) -> StatePath {
        let path: StatePath = format!("multisig/{store}/{suffix}").parse().unwrap();
        self.rows.insert(path.clone(), value);
        path
    }

    fn open(&mut self, case: &Case, expires: u64) -> StatePath {
        self.open_with(case, expires, &voters(1, &[b"first"]))
    }

    fn open_with(&mut self, case: &Case, expires: u64, voters: &[u8]) -> StatePath {
        let id = self.original(case.nonce);
        let value = wrap::<Pending>(&pack(&[
            network().as_bytes(),
            &self.owner,
            &pack(&[&[case.nonce; 32]]),
            &pack(&[id.as_ref()]),
            case.hash.as_ref(),
            &[0],
            &case.body,
            &1_u64.to_le_bytes(),
            &expires.to_le_bytes(),
            voters,
        ]));
        self.put("proposal", &format!("{}/{id}", self.account()), value)
    }

    /// The terminal row and the execution row, without an approval outcome. The deadline is 2.
    /// An expired proposal was closed at that time, and every other one at the time 1.
    fn close(&mut self, case: &Case, status: u32) -> [StatePath; 2] {
        self.close_at(case, status, if status == EXPIRED { 2 } else { 1 })
    }

    fn close_at(&mut self, case: &Case, status: u32, time: u64) -> [StatePath; 2] {
        let id = self.original(case.nonce);
        let name = pack(&[id.as_ref()]);
        let value = pack(&[
            network().as_bytes(),
            &pack(&[&[case.nonce; 32]]),
            &name,
            &[0],
            &case.body,
            &1_u64.to_le_bytes(),
            &2_u64.to_le_bytes(),
            &[0; 8],
        ]);
        let terminal = pack(&[
            &self.owner,
            &name,
            case.hash.as_ref(),
            &value,
            &status.to_le_bytes(),
            &time.to_le_bytes(),
        ]);
        let execution = pack(&[
            &terminal,
            &self.owner,
            &case.height.to_le_bytes(),
            case.entry.as_ref(),
        ]);
        let account = self.account();
        [
            self.put(
                "proposal-terminal",
                &format!("{account}/{id}"),
                wrap::<Terminal>(&terminal),
            ),
            self.put(
                "proposal-terminal-execution",
                &format!("{}/{account}/{id}", case.entry),
                wrap::<Execution>(&execution),
            ),
        ]
    }

    fn outcome(&mut self, case: &Case, status: u32) -> StatePath {
        let id = self.original(case.nonce);
        let value = wrap::<Outcome>(&pack(&[
            &self.owner,
            &self.owner,
            &pack(&[id.as_ref()]),
            case.hash.as_ref(),
            &status.to_le_bytes(),
            &case.height.to_le_bytes(),
            case.entry.as_ref(),
        ]));
        self.put(
            "approval-outcome",
            &format!("{}/{}/{id}", case.entry, self.account()),
            value,
        )
    }

    fn finish(&mut self, case: &Case) -> StatePath {
        self.close(case, FINALIZED);
        self.outcome(case, EXECUTED)
    }

    /// What a change of the controller leaves in the old release: the registration and the
    /// signer index of `next` instead of the old ones, and every closed proposal under the
    /// old account.
    fn change_controller(&mut self, next: Option<&Self>) {
        self.rows
            .retain(|path, _| !matches!(group(path), Ok("account" | "signatory")));
        if let Some(next) = next {
            self.rows.extend(next.rows.clone());
            self.addresses.extend(next.addresses.clone());
        }
    }

    fn registry(&self) -> Rows {
        let mut rows = registry_rows(&self.rows);
        super::super::multisig_registry::convert(&mut rows, &self.addresses).unwrap();
        rows
    }

    fn check(&self) -> Result<Reservations, Refusal> {
        reservations(&self.rows, Some(&self.registry())).map(|(slots, _)| slots)
    }

    /// The table of the old State, with keys that block A created.
    fn table(&self, undo: Option<&StatePath>) -> String {
        let table = Table {
            revert: undo.map(|path| (path.clone(), None)).into_iter().collect(),
            blocks: self.rows.clone(),
        };
        norito::json::to_json_bounded(&table, 1 << 20).unwrap()
    }

    /// The old address of the account.
    fn address(&self) -> String {
        let id = predecessor_id_bytes(&self.controller).unwrap();
        retired_literal(&id, TAIRA_DISCRIMINANT).unwrap()
    }

    /// Require that the cut is accepted and that the target has exactly these reservations,
    /// each under both names, and besides them only the converted registry.
    fn reserves<const N: usize>(&self, slots: [(Hash, (Hash, Hash)); N]) {
        let slots = Reservations::from(slots);
        assert_eq!(slots.len(), N);
        assert_eq!(self.check(), Ok(slots.clone()));
        let (rows, evidence) = self.project().unwrap();
        let mut expected = self.registry();
        for (original, (mapped, instructions)) in &slots {
            let value = rows[&reservation(*original)].clone();
            // A row ends with its three hashes, each after its length.
            let mut content = Vec::new();
            for hash in [original, mapped, instructions] {
                let hash: &[u8; 32] = hash.as_ref();
                content.push(32);
                content.extend_from_slice(hash);
            }
            assert!(value.ends_with(&content));
            for name in [original, mapped] {
                assert!(expected.insert(reservation(*name), value.clone()).is_none());
            }
        }
        assert_eq!(rows, expected);
        assert_eq!(evidence.commitment(), measure_reserved(&slots).unwrap());
    }

    fn refusal(&self) -> Refusal {
        self.check().unwrap_err()
    }

    /// The complete projection, as the conversion calls it.
    fn project(&self) -> Result<(Rows, Evidence), Refusal> {
        self.project_at(EARLIEST, CUT)
    }

    fn project_at(&self, height: u64, time: u64) -> Result<(Rows, Evidence), Refusal> {
        let mut rows = self.rows.clone();
        let evidence = project(
            height,
            time,
            [7; 32],
            &mut rows,
            std::iter::empty(),
            &self.addresses,
        )?;
        Ok((rows, evidence))
    }
}

fn named(table: &str) -> Checked<Vec<Archived>> {
    ended_rows(table).map_err(|refusal| refusal.code)
}

/// The approvals of an open proposal as the old release writes them. `count` stands before them.
fn voters(count: u64, accounts: &[&[u8]]) -> Vec<u8> {
    [count.to_le_bytes().as_slice(), &pack(accounts)].concat()
}

fn registry_rows(rows: &Rows) -> Rows {
    rows.iter()
        .filter(|(path, _)| matches!(group(path), Ok("account" | "signatory")))
        .map(|(path, value)| (path.clone(), value.clone()))
        .collect()
}

fn reservation(id: Hash) -> StatePath {
    format!("multisig/reservation/{id}").parse().unwrap()
}

#[test]
fn every_further_finished_proposal_is_accepted_and_reserved_under_both_names() {
    let mut source = Source::new();
    let other: StatePath = "other/row".parse().unwrap();
    source.rows.insert(other.clone(), vec![1]);
    let mut digests = BTreeSet::new();
    for nonce in 1..=4 {
        source.finish(&case(nonce));
        let (rows, evidence) = source.project().unwrap();
        let mut expected = source.registry();
        expected.insert(other.clone(), vec![1]);
        for nonce in 1..=nonce {
            let (original, mapped) = source.names(nonce);
            assert_ne!(original, mapped);
            let [first, second] = [original, mapped].map(reservation);
            assert_eq!(rows[&first], rows[&second]);
            for path in [first, second] {
                expected.insert(path.clone(), rows[&path].clone());
            }
        }
        // Only the registry, the reservations and the foreign row remain.
        assert_eq!(rows, expected);
        let table = evidence.commitment();
        assert_eq!(table.count, u32::from(nonce));
        assert_eq!(evidence.reservation_count(), 2 * usize::from(nonce));
        assert_eq!(
            evidence.registry,
            measure(source.registry().iter()).unwrap()
        );
        assert_eq!(measure_taira_reservations(&rows).unwrap(), table);
        verify_transition(&rows, std::iter::empty()).unwrap();
        evidence.recheck().unwrap();
        assert!(digests.insert(table.sha256));
    }
}

/// WORKING CHOICE, owner question 18: a deadline after the cut stops nothing any more. Before
/// 26 December 2026 this State was refused (1324).
#[test]
fn an_open_proposal_ends_with_the_cut_whatever_its_deadline_and_keeps_both_names_reserved() {
    let mut source = Source::new();
    source.finish(&case(1));
    let slots = [1, 2, 3].map(|nonce| source.slot(&case(nonce)));
    let mut tables = BTreeSet::new();
    for (first, second) in [(CUT - 1, 2), (CUT, CUT + 1), (u64::MAX, 0)] {
        source.open(&case(2), first);
        source.open(&case(3), second);
        // Exactly the registry and the three reservations, so no open proposal and no approval.
        source.reserves(slots);
        let (rows, evidence) = source.project().unwrap();
        assert_eq!(
            measure_taira_reservations(&rows).unwrap(),
            evidence.commitment()
        );
        tables.insert(evidence.commitment().sha256);
    }
    // A closed proposal has the same reservation as the open one had.
    let mut closed = Source::new();
    for nonce in 1..=3 {
        closed.finish(&case(nonce));
    }
    tables.insert(closed.project().unwrap().1.commitment().sha256);
    assert_eq!(tables.len(), 1);
}

#[test]
fn every_ended_proposal_is_named_with_its_account_its_deadline_and_its_approvals() {
    let mut source = Source::new();
    source.finish(&case(1));
    assert_eq!(named(&source.table(None)), Ok(Vec::new()));
    let two = voters(2, &[b"first", b"second"]);
    let paths = [
        (source.open(&case(2), CUT - 1), CUT - 1, 1),
        (source.open_with(&case(3), u64::MAX, &two), u64::MAX, 2),
    ];
    let row = |(path, deadline, approvals): (StatePath, u64, u64)| {
        let bytes: Vec<_> = source.rows[&path].iter().map(u8::to_string).collect();
        Archived {
            table: "smart_contract_state",
            key: format!("{path} deadline_ms={deadline} approvals={approvals}"),
            owner: source.address(),
            why: "an open multisig proposal: every one ends with the cut",
            signed: false,
            undo: false,
            sha256: hex::encode(Sha256::digest(format!("[{}]", bytes.join(",")))),
            kept: false,
            detail: String::new(),
        }
    };
    let mut expected = paths.map(row).to_vec();
    expected.sort_by(|left, right| left.key.cmp(&right.key));
    assert_eq!(named(&source.table(None)), Ok(expected));
    // Another table of the storage belongs to nobody here.
    source.rows.insert("other/row".parse().unwrap(), vec![1]);
    assert_eq!(named(&source.table(None)).unwrap().len(), 2);
    source.put("proposal", "damaged", vec![1]);
    assert_eq!(named(&source.table(None)), Err(1298));
}

#[test]
fn the_approvals_of_an_open_proposal_must_be_exactly_the_counted_ones() {
    let mut torn = voters(1, &[b"first"]);
    torn.pop();
    for (accepted, voters) in [
        (true, voters(0, &[])),
        (true, voters(2, &[b"first", b"second"])),
        (false, voters(2, &[b"first"])),
        (false, voters(1, &[b"first", b"second"])),
        (false, voters(2, &[b"first", b"first"])),
        (false, torn),
        (false, vec![0; 7]),
    ] {
        let mut source = Source::new();
        source.open_with(&case(1), CUT, &voters);
        let found = source.project().map(|_| ()).map_err(|refusal| refusal.code);
        assert_eq!(found, if accepted { Ok(()) } else { Err(1298) });
    }
}

/// A transaction of the old network can hold 16,447,456 bytes. Before 26 December 2026 a row of
/// more than 8 MiB refused every later cut (1292), and a closed proposal can never be removed.
#[test]
fn a_very_long_proposal_is_reserved_like_every_other_one() {
    let body = vec![1; (8 << 20) + 1];
    let long = Case {
        hash: Hash::new(&body),
        body,
        ..case(1)
    };
    let mut source = Source::new();
    source.open(&long, CUT);
    source.reserves([source.slot(&long)]);
    source.rows.retain(|path, _| group(path) != Ok("proposal"));
    source.finish(&long);
    source.reserves([source.slot(&long)]);
}

#[test]
fn a_changed_instruction_or_its_hash_refuses_the_proposal() {
    let mut body = case(1);
    body.body.push(0);
    let mut hash = case(1);
    hash.hash = Hash::new([0]);
    for changed in [body, hash] {
        let mut finished = Source::new();
        finished.finish(&changed);
        let mut open = Source::new();
        open.open(&changed, 1);
        for source in [finished, open] {
            let refusal = source.refusal();
            assert_eq!(refusal.code, 1305, "{refusal}");
            let id = source.original(1).to_string();
            assert!(refusal.text.contains(&id), "{refusal}");
        }
    }
}

#[test]
fn a_record_under_the_name_of_another_nonce_is_refused() {
    let mut source = Source::new();
    let path = source.open(&case(1), 1);
    let value = source.rows.remove(&path).unwrap();
    let suffix = format!("{}/{}", source.account(), source.original(2));
    source.put("proposal", &suffix, value);
    assert_eq!(source.refusal().code, 1305);
    // The same proposal cannot be open and finished.
    let mut twice = Source::new();
    twice.finish(&case(1));
    twice.open(&case(1), 1);
    assert_eq!(twice.refusal().code, 1301);
}

#[test]
fn every_terminal_record_needs_its_execution_and_its_outcome() {
    let mut source = Source::new();
    let effect = source.finish(&case(1));
    source.check().unwrap();
    let mut missing = source.clone();
    missing.rows.remove(&effect);
    let refusal = missing.refusal();
    assert_eq!(refusal.code, 1300);
    assert!(refusal.text.contains(&effect.to_string()), "{refusal}");
    let [terminal, execution] = source.close(&case(1), FINALIZED);
    let mut missing = source.clone();
    missing.rows.remove(&terminal);
    assert_eq!(missing.refusal().code, 1300);
    // Without the execution record neither the outcome nor the terminal row has a reason.
    source.rows.remove(&execution);
    assert_eq!(source.refusal().code, 1326);
    source.rows.remove(&effect);
    let refusal = source.refusal();
    assert_eq!(refusal.code, 1303);
    assert!(refusal.text.contains(&terminal.to_string()), "{refusal}");
}

#[test]
fn an_unfinished_approval_outcome_must_name_a_proposal_of_the_state() {
    let approval = |nonce: u8| {
        let mut approval = case(nonce);
        approval.entry = Hash::new([9, nonce]);
        approval
    };
    let mut source = Source::new();
    source.finish(&case(1));
    source.open(&case(2), 1);
    // One approval did not reach the quorum of either proposal.
    source.outcome(&approval(1), NOT_EXECUTED);
    source.outcome(&approval(2), NOT_EXECUTED);
    assert_eq!(source.check().unwrap().len(), 2);
    let mut instructions = approval(2);
    instructions.hash = Hash::new([0]);
    for (case, status, code) in [
        (approval(3), NOT_EXECUTED, 1326),
        (instructions, NOT_EXECUTED, 1326),
        (approval(2), EXECUTED, 1326),
        (approval(1), EXECUTED, 1326),
        (approval(2), 2, 1323),
    ] {
        let mut refused = source.clone();
        let path = refused.outcome(&case, status);
        let refusal = refused.refusal();
        assert_eq!(refusal.code, code, "{refusal}");
        if code == 1326 {
            assert!(refusal.text.contains(&path.to_string()), "{refusal}");
        }
    }
    // The key must be the one of the record.
    let path = source.outcome(&approval(2), NOT_EXECUTED);
    let value = source.rows.remove(&path).unwrap();
    source.put("approval-outcome", "elsewhere", value);
    assert_eq!(source.refusal().code, 1326);
}

// Decision of the owner, 25 December 2026, question 28. Before it the test was called
// `a_cancellation_needs_an_approved_wrapper_in_the_same_transaction`, and the first three States
// were refused.
#[test]
fn a_cancellation_is_reserved_with_and_without_an_approved_wrapper() {
    let mut wrapper = case(1);
    let canceled = case(2);
    wrapper.entry = canceled.entry;
    wrapper.height = canceled.height;
    let mut source = Source::new();
    source.close(&canceled, CANCELED);
    let slot = source.slot(&canceled);
    source.reserves([slot]);
    let mut other_transaction = source.clone();
    other_transaction.finish(&case(1));
    other_transaction.reserves([slot, source.slot(&case(1))]);
    let mut other_height = source.clone();
    other_height.finish(&Case {
        height: canceled.height + 1,
        ..wrapper.clone()
    });
    other_height.reserves([slot, source.slot(&wrapper)]);
    source.finish(&wrapper);
    source.reserves([slot, source.slot(&wrapper)]);
    // Any number of cancellations is possible, also in one transaction.
    let mut second = canceled.clone();
    second.nonce = 3;
    source.close(&second, CANCELED);
    let mut later = case(4);
    source.close(&later, CANCELED);
    let fourth = source.slot(&later);
    later.nonce = 5;
    source.finish(&later);
    source.reserves([
        slot,
        source.slot(&wrapper),
        source.slot(&second),
        fourth,
        source.slot(&later),
    ]);
}

#[test]
fn a_canceled_or_expired_record_must_still_prove_itself() {
    for status in [CANCELED, EXPIRED] {
        let closed = case(2);
        let mut source = Source::new();
        source.finish(&case(1));
        let mut sound = source.clone();
        let [terminal, execution] = sound.close(&closed, status);
        sound.reserves([source.slot(&case(1)), source.slot(&closed)]);
        for (gone, code) in [(&terminal, 1300), (&execution, 1303)] {
            let mut damaged = sound.clone();
            damaged.rows.remove(gone);
            let refusal = damaged.refusal();
            assert_eq!(refusal.code, code, "{refusal}");
            assert!(refusal.text.contains(&terminal.to_string()), "{refusal}");
        }
        // It did not run, so no outcome may say that it did.
        let effect = sound.outcome(&closed, EXECUTED);
        let refusal = sound.refusal();
        assert_eq!(refusal.code, 1326);
        assert!(refusal.text.contains(&effect.to_string()), "{refusal}");
        let mut changed = closed;
        changed.hash = Hash::new([0]);
        source.close(&changed, status);
        assert_eq!(source.refusal().code, 1305);
    }
}

// Decision of the owner, 25 December 2026, question 28. Before it the test was called
// `a_cancellation_signed_in_the_name_of_the_account_refuses_every_later_cut`. The members can sign
// a cancellation together in the name of the account (`execute_cancel` of the old release,
// `smartcontracts/isi/multisig.rs:1987`). It leaves the two closed records, no approved proposal
// and no outcome.
#[test]
fn a_cancellation_signed_in_the_name_of_the_account_is_reserved_at_every_later_cut() {
    let mut source = Source::new();
    source.finish(&case(1));
    let closed = source.close(&case(2), CANCELED);
    let slots = [1, 2].map(|nonce| source.slot(&case(nonce)));
    source.reserves(slots);
    for (height, time) in [(EARLIEST, CUT), (EARLIEST + 72, u64::MAX)] {
        let (_, evidence) = source.project_at(height, time).unwrap();
        assert_eq!(evidence.reserved, Reservations::from(slots));
    }
    // The two records are the only reason for the second reservation.
    source.rows.retain(|path, _| !closed.contains(path));
    source.reserves([slots[0]]);
}

// Decisions of the owner, 25 December 2026, questions 22, 23 and 28. Before them the test was
// called `an_account_recovery_refuses_the_cut_for_its_cancellation_and_for_the_lost_account`.
// `FinalizeAccountRecovery` of the old release (`smartcontracts/isi/account.rs:825` and `:834`)
// closes the open proposals of the account in its own transaction, without an approved proposal
// and without an outcome (`smartcontracts/isi/multisig.rs:3039`): as expired after the deadline,
// else as canceled. Then it replaces the controller (`:1025`) and removes the registration.
#[test]
fn an_account_recovery_leaves_every_closed_proposal_reserved() {
    // Other signers, one signer with the quorum 1 as in the recovery that is pending on the
    // network, or a single key without a registration.
    let single = Source::of(&[(9, 1)], 1);
    for next in [Some(Source::with_another_signer()), Some(single), None] {
        let mut source = Source::new();
        source.finish(&case(1));
        let mut before = source.clone();
        before.change_controller(next.as_ref());
        before.reserves([source.slot(&case(1))]);
        let canceled = case(2);
        let expired = Case {
            entry: canceled.entry,
            height: canceled.height,
            ..case(3)
        };
        source.close(&canceled, CANCELED);
        source.close(&expired, EXPIRED);
        source.change_controller(next.as_ref());
        assert!(!source.rows.contains_key(&source.registration()));
        source.reserves([1, 2, 3].map(|nonce| source.slot(&case(nonce))));
    }
}

#[test]
fn one_transaction_may_finish_two_proposals_of_an_account() {
    let mut source = Source::new();
    source.finish(&case(1));
    let mut second = case(1);
    second.nonce = 2;
    source.finish(&second);
    assert_eq!(source.check().unwrap().len(), 2);
}

// Decision of the owner, 25 December 2026, question 22. Before it the test was called
// `an_expired_record_refuses_the_cut_and_says_that_nothing_removes_it`. An approval after the
// deadline closes the proposal and leaves an outcome (`execute_approve` of the old release,
// `smartcontracts/isi/multisig.rs:1906` to `:1922`). An invalidation leaves no outcome.
#[test]
fn an_expired_record_is_reserved_with_and_without_a_late_approval() {
    let mut source = Source::new();
    source.finish(&case(1));
    source.close(&case(2), EXPIRED);
    let slots = [1, 2].map(|nonce| source.slot(&case(nonce)));
    source.reserves(slots);
    source.outcome(&case(2), NOT_EXECUTED);
    source.reserves(slots);
    // An approval before the deadline that did not reach the quorum.
    source.outcome(
        &Case {
            entry: Hash::new([9]),
            height: 50,
            ..case(2)
        },
        NOT_EXECUTED,
    );
    source.reserves(slots);
}

#[test]
fn an_unknown_status_is_refused_by_name() {
    for status in [3, 256, u32::MAX] {
        let mut source = Source::new();
        source.close(&case(1), status);
        let refusal = source.refusal();
        assert_eq!(refusal.code, 1323);
        let id = source.original(1).to_string();
        assert!(refusal.text.contains(&id), "{refusal}");
        assert!(refusal.text.contains(&status.to_string()), "{refusal}");
    }
}

// The old release compares the time of the block with the deadline before it closes a proposal
// (`smartcontracts/isi/multisig.rs:1906`, `:2116` and `:3061`).
#[test]
fn a_closed_record_with_a_time_that_does_not_fit_its_status_is_refused_by_name() {
    for (status, name) in [
        (FINALIZED, "finalized"),
        (CANCELED, "canceled"),
        (EXPIRED, "expired"),
    ] {
        // The deadline is 2.
        for time in [1, 2, 3, u64::MAX] {
            let mut source = Source::new();
            source.close_at(&case(1), status, time);
            if status == FINALIZED {
                source.outcome(&case(1), EXECUTED);
            }
            if (status == EXPIRED) == (time >= 2) {
                source.reserves([source.slot(&case(1))]);
                continue;
            }
            let refusal = source.refusal();
            assert_eq!(refusal.code, 1327);
            let expected = format!(
                "proposal {} is recorded as {name} at {time} ms, but its deadline is 2 ms",
                source.original(1)
            );
            assert!(refusal.text.starts_with(&expected), "{refusal}");
            assert!(source.project().is_err());
        }
    }
}

// Decision of the owner, 25 December 2026, question 23. Before it the test was called
// `a_proposal_of_an_account_that_is_missing_in_one_form_is_refused_by_name`, and the closed
// proposal was refused like the open one. The decision does not name an open proposal.
#[test]
fn a_closed_proposal_needs_no_registered_account_and_an_open_one_does() {
    let [mut closed, mut open] = [Source::new(), Source::new()];
    closed.finish(&case(1));
    let path = open.open(&case(1), 1);
    let ended = Ended {
        path,
        account: open.address(),
        expires: 1,
        approvals: 1,
    };
    let expected = Reservations::from([closed.slot(&case(1))]);
    let registry = closed.registry();
    let without_accounts = |rows: &Rows| {
        let mut rows = rows.clone();
        rows.retain(|path, _| group(path) != Ok("account"));
        rows
    };
    for (source, ended) in [(&closed, Vec::new()), (&open, vec![ended])] {
        assert_eq!(
            reservations(&source.rows, Some(&registry)),
            Ok((expected.clone(), ended))
        );
    }
    let unregistered = [&closed, &open].map(|source| Source {
        rows: without_accounts(&source.rows),
        ..source.clone()
    });
    for ([closed, open], registry) in [
        (&unregistered, &registry),
        (&[closed, open], &without_accounts(&registry)),
    ] {
        assert_eq!(
            reservations(&closed.rows, Some(registry)),
            Ok((expected.clone(), Vec::new()))
        );
        let refusal = reservations(&open.rows, Some(registry)).unwrap_err();
        assert_eq!(refusal.code, 1325);
        for part in [
            open.original(1).to_string(),
            open.account().to_string(),
            "is not closed, but its account is not registered".into(),
            "no transaction is known that causes this".into(),
        ] {
            assert!(refusal.text.contains(&part), "{refusal}");
        }
    }
}

// Decision of the owner, 25 December 2026, question 23. Before it the test was called
// `a_signer_change_refuses_the_proposals_of_the_old_account_and_not_those_of_the_new_one`. One
// signer stays, one goes and one comes. The old release removes the registration
// (`smartcontracts/isi/multisig.rs:1085` to `:1090`), stores the new one (`:1193`) and rewrites
// the signer index (`:2580`). The closed proposals keep the old account.
#[test]
fn a_signer_change_reserves_the_proposals_of_the_old_and_of_the_new_account() {
    let mut next = Source::with_another_signer();
    next.finish(&case(3));
    next.reserves([next.slot(&case(3))]);
    let mut source = Source::new();
    source.finish(&case(1));
    source.finish(&case(2));
    let before = registry_rows(&source.rows);
    source.change_controller(Some(&next));
    let after = registry_rows(&source.rows);
    assert_eq!((before.len(), after.len()), (3, 3));
    let kept: Vec<_> = before
        .keys()
        .filter(|path| after.contains_key(*path))
        .collect();
    assert_eq!(kept.len(), 1);
    assert_eq!(group(kept[0]), Ok("signatory"));
    assert_ne!(before[kept[0]], after[kept[0]]);
    source.reserves([
        source.slot(&case(1)),
        source.slot(&case(2)),
        next.slot(&case(3)),
    ]);
}

// Decision of the owner, 25 December 2026, question 23. The same signers, but another quorum. The
// approved proposal that contains the change keeps the old account in all its records
// (`execute_approve` of the old release, `smartcontracts/isi/multisig.rs:1958` to `:1975`).
#[test]
fn a_quorum_change_reserves_the_proposals_of_the_old_account() {
    let next = Source::of(&[(3, 2), (7, 1)], 2);
    let mut source = Source::new();
    source.finish(&case(1));
    source.finish(&case(2));
    let before = registry_rows(&source.rows);
    source.change_controller(Some(&next));
    let after = registry_rows(&source.rows);
    for (path, row) in &before {
        let signer = group(path) == Ok("signatory");
        assert_eq!(after.contains_key(path), signer);
        assert_ne!(after.get(path), Some(row));
    }
    assert_ne!(source.account(), next.account());
    source.reserves([1, 2].map(|nonce| source.slot(&case(nonce))));
}

// Decisions of the owner, 25 December 2026, questions 22 and 23. A signer change must first
// invalidate the open proposals (`require_no_outstanding_proposals` of the old release,
// `smartcontracts/isi/multisig.rs:1034` and `:3013`). A signer change of the account `58855a71…`
// would leave this shape for the one proposal that is open today, `4846850b…`.
#[test]
fn a_signer_change_leaves_an_old_open_proposal_expired_and_reserved() {
    let mut source = Source::new();
    source.finish(&case(1));
    let path = source.open(&case(2), 1);
    let slots = [1, 2].map(|nonce| source.slot(&case(nonce)));
    source.reserves(slots);
    source.rows.remove(&path);
    // The members sign the change in the name of the account, so there is no approved proposal.
    source.close(&case(2), EXPIRED);
    source.change_controller(Some(&Source::with_another_signer()));
    source.reserves(slots);
    // Or they approve a proposal with both instructions. It ends in the same transaction.
    let change = Case {
        entry: case(2).entry,
        height: case(2).height,
        ..case(3)
    };
    source.finish(&change);
    source.reserves([slots[0], slots[1], source.slot(&change)]);
}

// Until the decision of the owner of 25 December 2026 the proposals 2, 3 and 4 were reasons too,
// and until 26 December the open proposal 5.
#[test]
fn one_run_names_every_reason_and_a_damaged_row_stops_it() {
    let mut source = Source::new();
    source.finish(&case(1));
    source.close(&case(2), EXPIRED);
    source.close(&case(3), EXPIRED);
    source.close(&case(4), CANCELED);
    let open = source.open(&case(5), CUT);
    let outcome = source.outcome(&case(6), NOT_EXECUTED);
    let [terminal, execution] = source.close(&case(7), FINALIZED);
    source.rows.remove(&execution);
    let codes = |refusal: &Refusal| {
        let report = refusal.report();
        assert_eq!(
            report.lines().next(),
            format!("multisig_refused={refusal}").lines().next()
        );
        report.lines().last().unwrap().to_owned()
    };
    let refusal = source.project().err().unwrap();
    assert_eq!(refusal.code, 1326);
    assert_eq!(
        codes(&refusal),
        "multisig_codes=1326 1303 (no check stopped early)"
    );
    let mut rows = source.rows.clone();
    let touched = project(
        EARLIEST,
        CUT,
        [7; 32],
        &mut rows,
        std::iter::once(&open),
        &source.addresses,
    )
    .err()
    .unwrap();
    assert_eq!(touched.code, 1296);
    assert_eq!(
        codes(&touched),
        "multisig_codes=1296 1326 1303 (no check stopped early)"
    );
    assert_eq!(rows, source.rows);
    // Without its registration the open proposal is a further reason, and no closed one is.
    let mut unregistered = source.clone();
    unregistered.change_controller(None);
    let unregistered = unregistered.project().err().unwrap();
    assert_eq!(
        codes(&unregistered),
        "multisig_codes=1325 1326 1303 (no check stopped early)"
    );
    // The open proposal is no reason by itself. Block A touched its row, or its account is gone.
    for (refusal, count) in [(&refusal, 0), (&touched, 1), (&unregistered, 1)] {
        assert_eq!(refusal.text.matches("\nAlso ").count(), 1 + count);
        let open = source.original(5).to_string();
        assert_eq!(refusal.text.matches(&open).count(), count, "{refusal}");
        for path in [outcome.to_string(), terminal.to_string()] {
            assert_eq!(refusal.text.matches(&path).count(), 1, "{refusal}");
        }
        for nonce in 1..=4 {
            let accepted = source.original(nonce).to_string();
            assert!(!refusal.text.contains(&accepted), "{refusal}");
        }
    }
    source.put("proposal", "damaged", vec![1]);
    let damaged = source.project().err().unwrap();
    assert_eq!(damaged.code, 1298);
    assert!(!damaged.text.contains("\nAlso "), "{damaged}");
    assert_eq!(
        codes(&damaged),
        "multisig_codes=1298 (a check stopped early, so there can be more)"
    );
}

#[test]
fn a_registration_without_its_accounts_hides_no_other_reason() {
    let mut source = Source::new();
    source.close(&case(1), EXPIRED);
    source.open(&case(2), CUT);
    let outcome = source.outcome(&case(3), NOT_EXECUTED);
    let missing = source.addresses.keys().next().unwrap().clone();
    source.addresses.remove(&missing);
    let refusal = source.project().err().unwrap();
    assert_eq!(
        refusal.report().lines().last(),
        Some("multisig_codes=1326 1133 (a check stopped early, so there can be more)")
    );
    for part in [
        missing,
        outcome.to_string(),
        "Not checked because of this: the other registrations, the index of their signers, and \
         whether each open proposal has its account under the new ID"
            .into(),
    ] {
        assert!(refusal.text.contains(&part), "{refusal}");
    }
    for nonce in [1, 2] {
        let accepted = source.original(nonce).to_string();
        assert!(!refusal.text.contains(&accepted), "{refusal}");
    }
}

#[test]
fn a_refusal_of_many_proposals_gives_its_advice_once_and_ends_with_its_codes() {
    let mut source = Source::new();
    for nonce in 1..=42 {
        source.open(&case(nonce), CUT);
    }
    // Every open proposal ends with the cut. Only the missing registration refuses it.
    assert_eq!(source.check().unwrap().len(), 42);
    source.change_controller(None);
    let report = source.refusal().report();
    for nonce in 1..=42 {
        let id = source.original(nonce).to_string();
        assert_eq!(report.matches(&id).count(), 1);
    }
    assert_eq!(report.matches("give the code to the developers").count(), 1);
    assert_eq!(report.lines().count(), 2);
    assert_eq!(
        report.lines().last(),
        Some("multisig_codes=1325 (no check stopped early)")
    );
    assert!(report.len() < 12_000, "{}", report.len());
}

/// This shows a limit of the rule. It checks the rows that are there, and it cannot know that a
/// complete group of rows is missing. What protects against that is the proof that the source
/// State is the one of the network: all four validators must have the same `source_snapshot`.
#[test]
fn a_missing_group_of_rows_is_not_refused_and_changes_only_a_compared_value() {
    let mut source = Source::new();
    source.finish(&case(1));
    let mut fewer = source.clone();
    source.finish(&case(2));
    let (_, complete) = source.project().unwrap();
    // Without the three rows of a proposal the value to sign changes.
    fewer.reserves([source.slot(&case(1))]);
    let (_, less) = fewer.project().unwrap();
    assert_ne!(less.commitment(), complete.commitment());
    // Without a registration and its signers it stays, and only the digest of the registry changes.
    fewer = source.clone();
    fewer.change_controller(None);
    let (_, less) = fewer.project().unwrap();
    assert_eq!(less.commitment(), complete.commitment());
    assert_ne!(less.registry, complete.registry);
}

#[test]
fn a_registration_without_its_accounts_names_the_missing_ones() {
    let mut source = Source::new();
    source.finish(&case(1));
    let complete = source.addresses.clone();
    for missing in complete.keys() {
        source.addresses = complete.clone();
        source.addresses.remove(missing);
        let refusal = source.project().err().unwrap();
        assert_eq!(refusal.code, 1133);
        for literal in complete.keys() {
            assert_eq!(
                refusal.text.contains(literal),
                literal == missing,
                "{refusal}"
            );
        }
        assert!(refusal.text.contains("Register the same account again"));
    }
    source.addresses = complete;
    source.rows.retain(|path, _| group(path) != Ok("signatory"));
    let refusal = source.project().err().unwrap();
    assert_eq!(refusal.code, 1144);
    assert!(refusal.text.contains("do not fit together"), "{refusal}");
}

#[test]
fn a_block_a_that_touched_a_multisig_row_names_the_row() {
    let mut source = Source::new();
    let path = source.finish(&case(1));
    let refusal = project(
        EARLIEST,
        CUT,
        [7; 32],
        &mut source.rows,
        std::iter::once(&path),
        &source.addresses,
    )
    .err()
    .unwrap();
    assert_eq!(refusal.code, 1296);
    assert!(refusal.text.contains(&path.to_string()), "{refusal}");
}

/// The whole contract table in the form of the State, with keys that block A created.
#[derive(JsonSerialize)]
struct Table {
    revert: BTreeMap<StatePath, Option<Vec<u8>>>,
    blocks: Rows,
}

#[test]
fn the_table_conversion_hands_over_the_block_time_and_the_undo_keys() {
    let mut source = Source::new();
    source.finish(&case(1));
    let open = source.open(&case(2), CUT + 1);
    let convert = |undo: Option<&StatePath>, time: u64| {
        let raw = source.table(undo);
        let none = super::super::asset_state::Sources::default();
        super::super::asset_state::custody(&raw, &source.addresses, &none, EARLIEST, time, [7; 32])
            .map(|(_, evidence, _)| evidence.commitment().count)
    };
    assert_eq!(convert(None, DONOR_TIME - 1), Err(1290));
    assert_eq!(convert(None, CUT), Ok(2));
    assert_eq!(convert(Some(&open), CUT), Err(1296));
}

#[test]
fn an_unknown_store_refuses_the_cut_and_a_cut_too_early_has_only_a_code() {
    let mut source = Source::new();
    source.finish(&case(1));
    assert!(source.project_at(EARLIEST, DONOR_TIME).is_ok());
    for (height, time) in [(EARLIEST - 1, DONOR_TIME), (EARLIEST, DONOR_TIME - 1)] {
        let refusal = source.project_at(height, time).err().unwrap();
        assert_eq!((refusal.code, refusal.text.as_str()), (1290, ""));
        assert_eq!(refusal.to_string(), "1290");
    }
    let path = source.put("invented", "row", vec![1]);
    let refusal = source.project().err().unwrap();
    assert_eq!(refusal.code, 1291);
    assert!(refusal.text.contains(&path.to_string()), "{refusal}");
}

#[test]
fn the_target_keeps_only_the_registry_and_a_table_that_is_not_empty() {
    let mut source = Source::new();
    source.finish(&case(1));
    let (rows, _) = source.project().unwrap();
    verify_transition(&rows, std::iter::empty()).unwrap();
    for store in [
        "proposal",
        "proposal-terminal",
        "proposal-terminal-execution",
        "approval-outcome",
        "unknown",
    ] {
        let mut other = rows.clone();
        other.insert(format!("multisig/{store}/a").parse().unwrap(), vec![1]);
        assert_eq!(
            verify_transition(&other, std::iter::empty()),
            Err(1321),
            "{store}"
        );
    }
    assert_eq!(
        verify_transition(&source.registry(), std::iter::empty()),
        Err(1320)
    );
}

#[derive(JsonDeserialize)]
struct Stored {
    revert: BTreeMap<StatePath, Value>,
    blocks: BTreeMap<StatePath, Vec<u8>>,
}

/// The contract rows of a captured State, the keys of its undo image and its addresses. The
/// variable `folder` names a folder with one file for each member of the State. The addresses
/// come from the table that another program derived.
fn load(folder: &str) -> (Rows, Vec<StatePath>, BTreeMap<String, String>) {
    let folder = std::env::var(folder).expect("set the folder of the captured State");
    let table = std::env::var("TAIRA_ADDRESS_TABLE").expect("set TAIRA_ADDRESS_TABLE");
    let addresses: BTreeMap<String, String> = std::fs::read_to_string(table)
        .unwrap()
        .lines()
        .skip(1)
        .map(|line| {
            let mut fields = line.split('\t');
            let mut next = || fields.next().unwrap().to_owned();
            (next(), next())
        })
        .collect();
    let raw = std::fs::read_to_string(Path::new(&folder).join("world.smart_contract_state.json"))
        .unwrap();
    let Stored { revert, blocks } = norito::json::from_str(&raw).unwrap();
    (blocks, revert.into_keys().collect(), addresses)
}

fn captured(folder: &str) {
    let (blocks, undo, addresses) = load(folder);
    let originals: Rows = blocks
        .iter()
        .filter(|(path, _)| reserved(path))
        .map(|(path, value)| (path.clone(), value.clone()))
        .collect();
    let found: Vec<_> = GROUPS
        .iter()
        .map(|name| {
            let rows = originals
                .iter()
                .filter(|(path, _)| group(path) == Ok(*name));
            let (count, digest) = measure(rows).unwrap();
            (*name, count, hex::encode(digest))
        })
        .collect();
    // Two reconstructions of the old executor's work gave these rows.
    let known = [
        (
            "account",
            41,
            "ca289b7a70d22f36c6218d1d36fe64311a55c5eb68bbb0c69f25f06c6637dd08",
        ),
        (
            "approval-outcome",
            85,
            "95e819543ba629f50fe350820c74070dd46c14c7c7e2786c651d4208aea9afa7",
        ),
        (
            "proposal",
            1,
            "836d847c919fa68f847ce1c049428af0f8a54615d37328b745c02b010d74625a",
        ),
        (
            "proposal-terminal",
            86,
            "67a60f2e1262561b6184fbebf6ace17e824a09ec0bd671316a015e54cdd3d64c",
        ),
        (
            "proposal-terminal-execution",
            86,
            "dab900f9ab2c2f83ef60e982ecaf04a8a24e9ac6ef92b56b597eb9c254d07e69",
        ),
        (
            "signatory",
            68,
            "c22813b5f79263ee54e8413b68a867b37e12a28baefed2281565f17cb7e16e14",
        ),
    ];
    assert_eq!(
        found,
        known.map(|(name, count, digest)| (name, count, digest.to_owned()))
    );
    let mut rows = blocks.clone();
    let evidence = project(
        EARLIEST,
        DONOR_TIME,
        [7; 32],
        &mut rows,
        undo.iter(),
        &addresses,
    )
    .unwrap();
    let table = evidence.commitment();
    assert_eq!((table.count, evidence.reservation_count()), (87, 174));
    assert_eq!(
        hex::encode(table.sha256),
        "1c902f6479790bdfaf556de7013676f82d94aa1b2dd78ba1d92a89315ba74bde"
    );
    evidence.recheck().unwrap();
    verify_transition(&rows, std::iter::empty()).unwrap();
    assert_eq!(rows.len(), blocks.len() - originals.len() + 109 + 174);
    // The converted registry: 41 accounts and 68 signers, with the digest that another program
    // (`registry.py`) derives from the old rows.
    assert_eq!(registrations(&rows), [41, 68]);
    let (count, digest) = measure(
        rows.iter()
            .filter(|(path, _)| reserved(path) && !path.as_ref().contains("/reservation/")),
    )
    .unwrap();
    assert_eq!(count, 109);
    assert_eq!(
        hex::encode(digest),
        "5fc77e8fffc9bab5fb00e3f193e6da85c41cce8de80054d56538179fa43e0472"
    );
    assert_eq!(evidence.registry, (count, digest));
    // The one proposal that nobody finished ends with the cut. It is named with its deadline and
    // its one approval.
    let folder = std::env::var(folder).unwrap();
    let raw = std::fs::read_to_string(Path::new(&folder).join("world.smart_contract_state.json"))
        .unwrap();
    let ended = named(&raw).unwrap();
    let [open] = ended.as_slice() else {
        panic!("the captured State has one open proposal");
    };
    assert!(
        open.key.ends_with(
            "/4846850b1b938b14b096b2f8832caa3773fec2a425b4010d49ea60210ec31a6b \
             deadline_ms=1793411445265 approvals=1"
        ),
        "{}",
        open.key
    );
    assert!(addresses.contains_key(&open.owner));
}

#[test]
#[ignore = "needs TAIRA_REAL_STATE and TAIRA_ADDRESS_TABLE"]
fn the_captured_state_at_22508_keeps_its_known_digests() {
    captured("TAIRA_REAL_STATE");
}

#[test]
#[ignore = "needs TAIRA_REAL_STATE_22483 and TAIRA_ADDRESS_TABLE"]
fn the_captured_state_at_22483_keeps_its_known_digests() {
    captured("TAIRA_REAL_STATE_22483");
}

/// The old importer refused every other set of rows. The rule accepts further proposals, so this
/// is what is left of that claim: no single captured row can be missing without a refusal or
/// another value to sign. It does not hold for a complete group of rows, see
/// `a_missing_group_of_rows_is_not_refused_and_changes_only_a_compared_value`. The first name of
/// this test was `no_captured_row_can_be_missing_unnoticed`.
#[test]
#[ignore = "needs TAIRA_REAL_STATE and TAIRA_ADDRESS_TABLE"]
fn no_single_captured_row_can_be_missing_unnoticed() {
    let (blocks, _, addresses) = load("TAIRA_REAL_STATE");
    let originals: Rows = blocks
        .into_iter()
        .filter(|(path, _)| reserved(path))
        .collect();
    let mut registry = registry_rows(&originals);
    super::super::multisig_registry::convert(&mut registry, &addresses).unwrap();
    let (known, _) = reservations(&originals, Some(&registry)).unwrap();
    assert_eq!((originals.len(), known.len()), (367, 87));
    for path in originals.keys() {
        let mut fewer = originals.clone();
        fewer.remove(path);
        if matches!(group(path), Ok("account" | "signatory")) {
            let mut fewer = registry_rows(&fewer);
            let result = super::super::multisig_registry::convert(&mut fewer, &addresses);
            assert!(matches!(result, Err(1144 | 1146)), "{path}");
        } else if let Ok((slots, _)) = reservations(&fewer, Some(&registry)) {
            assert_ne!(
                measure_reserved(&slots).unwrap(),
                measure_reserved(&known).unwrap(),
                "{path}"
            );
        }
    }
}
