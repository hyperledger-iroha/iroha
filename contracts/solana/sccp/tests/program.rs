//! Runs whole instructions over the loader's parameter layout, with a small stand-in for the
//! Solana runtime, the system program and the token, associated token and metadata programs.
//!
//! The stand-in keeps the rules that the program relies on: a failed instruction changes nothing,
//! only writable accounts change, lamports are conserved, and an account changes owner only
//! through the system program with its signature.

mod common;

use std::collections::BTreeMap;

use common::{certificate, instruction, keys, params, Json};
use sccp_taira_xor_solana::{
    account::Account,
    constants::{ASSOCIATED_TOKEN_PROGRAM, METADATA_PROGRAM, TOKEN_PROGRAM, UPGRADEABLE_LOADER},
    processor::{run, tag},
    record::{BURN, MINT, VOID},
    sys::{self, Meta, Runtime},
    token::SYSTEM_PROGRAM,
    wire::{message_id, QC_LEN},
    Error,
};

type Key = [u8; 32];
/// Failures of the stand-in programs; the program itself never returns it.
const REFUSED: Error = Error::BadInstruction;
const PAYER: Key = [0x11; 32];
const STRANGER: Key = [0x12; 32];

fn ensure(condition: bool) -> Result<(), Error> {
    if condition {
        Ok(())
    } else {
        Err(REFUSED)
    }
}

fn le(bytes: &[u8]) -> u64 {
    u64::from_le_bytes(bytes[..8].try_into().expect("eight bytes"))
}

struct Programs {
    program: Key,
    now_ms: u64,
    top_level: bool,
}

/// Resizes an account in the loader's memory, as the runtime does after a cross-program call.
fn resize(account: &Account, len: usize) {
    let old = account.data_len();
    assert!(len <= old + 10_240);
    // SAFETY: the harness reserves the growth space behind every account.
    unsafe {
        *account.len_ptr() = len as u64;
        if len > old {
            account.data()[old..].fill(0);
        }
    }
}

fn set_owner(account: &Account, owner: &Key) {
    // SAFETY: 32 writable bytes.
    unsafe { *account.owner_ptr().cast::<Key>() = *owner };
}

impl Programs {
    fn system(
        &self,
        data: &[u8],
        at: &dyn Fn(usize) -> Result<Account, Error>,
        signs: &dyn Fn(usize) -> bool,
    ) -> Result<(), Error> {
        let account = at(0)?;
        ensure(signs(0))?;
        match data[0] {
            2 => {
                let (to, amount) = (at(1)?, le(&data[4..]));
                ensure(
                    account.owner() == SYSTEM_PROGRAM
                        && account.data_len() == 0
                        && account.lamports() >= amount,
                )?;
                // SAFETY: two different accounts.
                unsafe {
                    *account.lamports_ptr() -= amount;
                    *to.lamports_ptr() += amount;
                }
            }
            8 => {
                ensure(account.owner() == SYSTEM_PROGRAM && account.data_len() == 0)?;
                resize(&account, le(&data[4..]) as usize);
            }
            1 => {
                ensure(account.owner() == SYSTEM_PROGRAM)?;
                set_owner(&account, data[4..36].try_into().expect("an address"));
            }
            other => panic!("system instruction {other}"),
        }
        Ok(())
    }

    /// A mint is `authority tag, authority, supply, decimals, initialized` as in the token program; a
    /// token account is `mint, owner, amount`.
    fn token(
        &self,
        data: &[u8],
        at: &dyn Fn(usize) -> Result<Account, Error>,
        signs: &dyn Fn(usize) -> bool,
    ) -> Result<(), Error> {
        let first = at(0)?;
        ensure(first.owner() == TOKEN_PROGRAM)?;
        // SAFETY: the calls below never hold two references to one account.
        let bytes = unsafe { first.data() };
        match data[0] {
            20 => {
                ensure(data.len() == 35 && data[34] == 0 && bytes.len() == 82 && bytes[45] == 0)?;
                bytes[0] = 1;
                bytes[4..36].copy_from_slice(&data[2..34]);
                bytes[44] = data[1];
                bytes[45] = 1;
            }
            14 | 15 => {
                let (mint, tokens) = if data[0] == 14 {
                    (first, at(1)?)
                } else {
                    (at(1)?, first)
                };
                let amount = le(&data[1..]);
                // SAFETY: a mint and a token account are different accounts here.
                let (mint_data, held) = unsafe { (mint.data(), tokens.data()) };
                ensure(mint.owner() == TOKEN_PROGRAM && tokens.owner() == TOKEN_PROGRAM)?;
                ensure(held.len() == 165 && held[..32] == *mint.key() && mint_data[44] == data[9])?;
                let (supply, balance) = (le(&mint_data[36..]), le(&held[64..]));
                let (authority, supply, balance) = if data[0] == 14 {
                    (
                        &mint_data[4..36],
                        supply.checked_add(amount),
                        balance.checked_add(amount),
                    )
                } else {
                    (
                        &held[32..64],
                        supply.checked_sub(amount),
                        balance.checked_sub(amount),
                    )
                };
                ensure(signs(2) && *at(2)?.key() == *authority)?;
                let (supply, balance) = (supply.ok_or(REFUSED)?, balance.ok_or(REFUSED)?);
                mint_data[36..44].copy_from_slice(&supply.to_le_bytes());
                held[64..72].copy_from_slice(&balance.to_le_bytes());
            }
            other => panic!("token instruction {other}"),
        }
        Ok(())
    }

    /// `CreateMetadataAccountV3` with the limits of the metadata program.
    fn metadata(
        &self,
        data: &[u8],
        at: &dyn Fn(usize) -> Result<Account, Error>,
        signs: &dyn Fn(usize) -> bool,
    ) -> Result<(), Error> {
        let (described, mint, authority, payer) = (at(0)?, at(1)?, at(2)?, at(3)?);
        ensure(*described.key() == metadata_account(mint.key()))?;
        ensure(described.owner() == SYSTEM_PROGRAM && mint.owner() == TOKEN_PROGRAM)?;
        // SAFETY: the reference ends with this line.
        ensure(unsafe { mint.data() }[4..36] == *authority.key() && signs(2) && signs(3))?;
        assert_eq!((data[0], at(4)?.key()), (33, authority.key()));
        let mut rest = &data[1..];
        let mut text = |limit: usize| {
            let len = u32::from_le_bytes(rest[..4].try_into().expect("a length")) as usize;
            assert!(len <= limit, "{len} bytes, not {limit}");
            let (text, after) = rest[4..].split_at(len);
            rest = after;
            String::from_utf8(text.to_vec()).expect("UTF-8")
        };
        assert_eq!((text(32), text(10)), ("Taira XOR".into(), "tXOR".into()));
        let uri = text(200);
        assert!(
            uri.ends_with(&format!("Taira network {}\"}}", "A1".repeat(32))),
            "{uri}"
        );
        assert_eq!(rest, [0; 7], "no fee or optional field, and not mutable");
        // SAFETY: two different accounts.
        unsafe {
            *payer.lamports_ptr() -= 1 << 24;
            *described.lamports_ptr() += 1 << 24;
        }
        resize(&described, 607);
        set_owner(&described, &METADATA_PROGRAM);
        Ok(())
    }

    fn associated(
        &self,
        data: &[u8],
        at: &dyn Fn(usize) -> Result<Account, Error>,
        signs: &dyn Fn(usize) -> bool,
    ) -> Result<(), Error> {
        assert_eq!(data, [1], "CreateIdempotent");
        let (payer, tokens, wallet, mint) = (at(0)?, at(1)?, at(2)?, at(3)?);
        ensure(signs(0) && *tokens.key() == token_account(wallet.key(), mint.key()))?;
        if tokens.owner() == SYSTEM_PROGRAM {
            let rent = sys::rent_exempt(165).expect("rent");
            ensure(payer.lamports() >= rent)?;
            // SAFETY: two different accounts.
            unsafe {
                *payer.lamports_ptr() -= rent;
                *tokens.lamports_ptr() += rent;
            }
            resize(&tokens, 165);
            set_owner(&tokens, &TOKEN_PROGRAM);
            // SAFETY: the only reference to the new account.
            let held = unsafe { tokens.data() };
            held[..32].copy_from_slice(mint.key());
            held[32..64].copy_from_slice(wallet.key());
        }
        // SAFETY: as above.
        let held = unsafe { tokens.data() };
        ensure(held[..32] == *mint.key() && held[32..64] == *wallet.key())
    }
}

impl Runtime for Programs {
    fn now_ms(&self) -> u64 {
        self.now_ms
    }

    fn program(&self) -> Key {
        self.program
    }

    fn is_top_level(&self) -> bool {
        self.top_level
    }

    fn invoke(
        &mut self,
        program: &Key,
        metas: &[Meta],
        data: &[u8],
        accounts: &[Account],
        signer: Option<Key>,
    ) -> Result<(), Error> {
        let account = |key: &Key| {
            accounts
                .iter()
                .find(|account| account.key() == key)
                .copied()
        };
        for meta in metas {
            // Programs need no account entry; every other account does, with at least these rights.
            let Some(own) = account(&meta.key) else {
                assert!(
                    [SYSTEM_PROGRAM, TOKEN_PROGRAM].contains(&meta.key),
                    "missing account"
                );
                continue;
            };
            ensure(!meta.writable || own.is_writable())?;
            ensure(!meta.signer || own.is_signer() || signer == Some(meta.key))?;
        }
        let at = |index: usize| account(&metas[index].key).ok_or(REFUSED);
        let signs = |index: usize| metas[index].signer;
        match *program {
            SYSTEM_PROGRAM => self.system(data, &at, &signs),
            TOKEN_PROGRAM => self.token(data, &at, &signs),
            ASSOCIATED_TOKEN_PROGRAM => self.associated(data, &at, &signs),
            METADATA_PROGRAM => self.metadata(data, &at, &signs),
            other => panic!("unknown program {other:?}"),
        }
    }
}

fn token_account(wallet: &Key, mint: &Key) -> Key {
    sys::find_address(&[wallet, &TOKEN_PROGRAM, mint], &ASSOCIATED_TOKEN_PROGRAM)
        .expect("an address")
        .0
}

fn metadata_account(mint: &Key) -> Key {
    sys::find_address(&[b"metadata", &METADATA_PROGRAM, mint], &METADATA_PROGRAM)
        .expect("an address")
        .0
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Stored {
    owner: Key,
    lamports: u64,
    data: Vec<u8>,
}

/// How an instruction names an account.
#[derive(Clone, Copy)]
struct Use {
    key: Key,
    signer: bool,
    writable: bool,
}

const fn payer(key: Key) -> Use {
    Use {
        key,
        signer: true,
        writable: true,
    }
}

const fn signer(key: Key) -> Use {
    Use {
        key,
        signer: true,
        writable: false,
    }
}

const fn writable(key: Key) -> Use {
    Use {
        key,
        signer: false,
        writable: true,
    }
}

const fn readonly(key: Key) -> Use {
    Use {
        key,
        signer: false,
        writable: false,
    }
}

/// An alteration of a ledger, an instruction's accounts and its data.
type Change<'a> = &'a dyn Fn(&mut Bank, &mut Vec<Use>, &mut Vec<u8>);

/// A ledger with one route of the vectors.
struct Bank {
    accounts: BTreeMap<Key, Stored>,
    program: Key,
    route: Key,
    mint: Key,
    now_ms: u64,
    /// Whether instructions belong to the transaction itself.
    top_level: bool,
}

impl Bank {
    /// A ledger with the final program and a payer, but no route yet.
    fn new(program: Key, deployment: &Json) -> Self {
        let route: Key = deployment.get("destination_word").array();
        let mint = sys::find_address(&[b"mint", &route], &program)
            .expect("an address")
            .0;
        let mut accounts = BTreeMap::new();
        for key in [PAYER, STRANGER] {
            accounts.insert(
                key,
                Stored {
                    owner: SYSTEM_PROGRAM,
                    lamports: 1 << 40,
                    data: Vec::new(),
                },
            );
        }
        let mut data = vec![0; 1000];
        data[0] = 3;
        accounts.insert(
            program_data(&program),
            Stored {
                owner: UPGRADEABLE_LOADER,
                lamports: sys::rent_exempt(data.len()).expect("rent"),
                data,
            },
        );
        let now_ms = deployment.get("pin").get("until_ms").number() - 1_000;
        Self {
            accounts,
            program,
            route,
            mint,
            now_ms,
            top_level: true,
        }
    }

    fn get(&self, key: &Key) -> Stored {
        self.accounts.get(key).cloned().unwrap_or(Stored {
            owner: SYSTEM_PROGRAM,
            lamports: 0,
            data: Vec::new(),
        })
    }

    /// Runs one instruction as a transaction.
    fn run(&mut self, uses: &[Use], data: &[u8]) -> Result<(), Error> {
        let mut input: Vec<u8> = (uses.len() as u64).to_le_bytes().to_vec();
        let mut places = Vec::new();
        for (index, account) in uses.iter().enumerate() {
            if let Some(first) = uses[..index]
                .iter()
                .position(|other| other.key == account.key)
            {
                input.extend([
                    u8::try_from(first).expect("few accounts"),
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                ]);
                continue;
            }
            // The loader gives a repeated account the rights of all its uses.
            let any = |right: fn(&Use) -> bool| {
                uses.iter()
                    .any(|other| other.key == account.key && right(other))
            };
            let stored = self.get(&account.key);
            places.push((account.key, any(|other| other.writable), input.len()));
            input.extend([
                0xff,
                any(|other| other.signer).into(),
                any(|other| other.writable).into(),
                0,
                0,
                0,
                0,
                0,
            ]);
            input.extend(account.key);
            input.extend(stored.owner);
            input.extend(stored.lamports.to_le_bytes());
            input.extend((stored.data.len() as u64).to_le_bytes());
            input.extend(&stored.data);
            input.resize((input.len() + 10_240).next_multiple_of(8) + 8, 0);
        }
        input.extend((data.len() as u64).to_le_bytes());
        input.extend(data);
        input.extend(self.program);

        let mut memory = vec![0_u64; input.len().div_ceil(8)];
        let base = memory.as_mut_ptr().cast::<u8>();
        // SAFETY: `memory` has room for `input` and starts at a multiple of 8.
        unsafe { std::ptr::copy_nonoverlapping(input.as_ptr(), base, input.len()) };
        sys::set_runtime(Box::new(Programs {
            program: self.program,
            now_ms: self.now_ms,
            top_level: self.top_level,
        }));
        // SAFETY: the memory holds the loader's layout and outlives the call.
        unsafe { run(base) }?;

        let read = |at: usize, len: usize| {
            // SAFETY: the ranges lie in `memory`: an account grows at most into its reserved space.
            unsafe { std::slice::from_raw_parts(base.add(at), len) }.to_vec()
        };
        let mut total = (0_u128, 0_u128);
        for (key, may_change, at) in places {
            let before = self.get(&key);
            let after = Stored {
                owner: read(at + 40, 32).try_into().expect("an address"),
                lamports: le(&read(at + 72, 8)),
                data: read(at + 88, le(&read(at + 80, 8)) as usize),
            };
            total = (
                total.0 + u128::from(before.lamports),
                total.1 + u128::from(after.lamports),
            );
            assert!(may_change || before == after, "a read-only account changed");
            if after.lamports == 0 {
                self.accounts.remove(&key);
            } else {
                assert!(
                    after.data.is_empty()
                        || Some(after.lamports) >= sys::rent_exempt(after.data.len()),
                    "rent"
                );
                self.accounts.insert(key, after);
            }
        }
        assert_eq!(total.0, total.1, "lamports are conserved");
        Ok(())
    }

    fn init_uses(&self) -> Vec<Use> {
        vec![
            payer(PAYER),
            writable(self.route),
            writable(self.mint),
            writable(metadata_account(&self.mint)),
            readonly(program_data(&self.program)),
            readonly(TOKEN_PROGRAM),
            readonly(METADATA_PROGRAM),
            readonly(SYSTEM_PROGRAM),
        ]
    }

    /// The record of a nonce from Taira.
    fn inbound(&self, nonce: &[u8]) -> Key {
        sys::find_address(&[b"inbound", &self.route, nonce], &self.program)
            .expect("an address")
            .0
    }

    /// The checkpoint of the header that starts at `at` in the instruction data.
    fn checkpoint(&self, data: &[u8], at: usize) -> Key {
        let height = &data[at + 48..at + 56];
        sys::find_address(&[b"checkpoint", &self.route, height], &self.program)
            .expect("an address")
            .0
    }

    fn uses(&self, data: &[u8]) -> Vec<Use> {
        let route = writable(self.route);
        let system = readonly(SYSTEM_PROGRAM);
        match data[0] {
            tag::SUBMIT => {
                let checkpoint = writable(self.checkpoint(data, 1 + QC_LEN));
                vec![payer(PAYER), route, checkpoint, system]
            }
            tag::APPLY_CONTROL => vec![route, readonly(self.checkpoint(data, 1))],
            tag::VOID_FROZEN => {
                vec![
                    payer(PAYER),
                    route,
                    writable(self.inbound(&data[1..9])),
                    system,
                ]
            }
            tag::FINALIZE | tag::VOID_EXPIRED => {
                let payload = payload(data);
                let checkpoint = readonly(self.checkpoint(data, 1));
                let record = writable(self.inbound(&payload[10..18]));
                if data[0] == tag::VOID_EXPIRED {
                    return vec![payer(PAYER), route, checkpoint, record, system];
                }
                let wallet: Key = payload
                    .get(96..128)
                    .and_then(|key| key.try_into().ok())
                    .unwrap_or_default();
                vec![
                    payer(PAYER),
                    route,
                    checkpoint,
                    record,
                    writable(self.mint),
                    writable(token_account(&wallet, &self.mint)),
                    readonly(wallet),
                    readonly(TOKEN_PROGRAM),
                    readonly(ASSOCIATED_TOKEN_PROGRAM),
                    system,
                ]
            }
            other => panic!("tag {other}"),
        }
    }

    fn supply(&self) -> u64 {
        le(&self.get(&self.mint).data[36..])
    }

    fn balance(&self, wallet: &Key) -> u64 {
        let stored = self.get(&token_account(wallet, &self.mint));
        if stored.data.is_empty() {
            0
        } else {
            le(&stored.data[64..])
        }
    }

    fn burn_uses(&self, owner: Key, nonce: u64) -> Vec<Use> {
        vec![
            payer(PAYER),
            signer(owner),
            writable(self.route),
            writable(self.mint),
            writable(token_account(&owner, &self.mint)),
            writable(self.record(&owner, nonce)),
            readonly(TOKEN_PROGRAM),
            readonly(SYSTEM_PROGRAM),
        ]
    }

    fn record(&self, owner: &Key, nonce: u64) -> Key {
        let number = nonce.to_be_bytes();
        sys::find_address(&[b"burn", &self.route, owner, &number], &self.program)
            .expect("an address")
            .0
    }

    fn buffer(&self, authority: &Key, number: u8) -> Key {
        sys::find_address(&[b"buffer", authority, &[number]], &self.program)
            .expect("an address")
            .0
    }

    /// Runs an instruction from a buffer of `PAYER` that is written in pieces of 900 bytes.
    fn run_buffered(&mut self, uses: &[Use], data: &[u8]) -> Result<(), Error> {
        self.run_buffered_by(PAYER, uses, data)
    }

    fn run_buffered_by(&mut self, authority: Key, uses: &[Use], data: &[u8]) -> Result<(), Error> {
        let buffer = self.buffer(&authority, 3);
        let len = u16::try_from(data.len()).expect("short").to_be_bytes();
        for (index, piece) in data.chunks(900).enumerate() {
            let mut write = vec![tag::WRITE_BUFFER, 3];
            write.extend(len);
            write.extend(u16::try_from(900 * index).expect("short").to_be_bytes());
            write.extend(piece);
            self.run(
                &[payer(authority), writable(buffer), readonly(SYSTEM_PROGRAM)],
                &write,
            )?;
        }
        let mut all = vec![signer(authority), readonly(buffer)];
        all.extend(uses);
        let result = self.run(&all, &[tag::RUN_BUFFER, 3]);
        self.run(
            &[payer(authority), writable(buffer)],
            &[tag::CLOSE_BUFFER, 3],
        )?;
        assert!(
            !self.accounts.contains_key(&buffer),
            "a closed buffer is gone"
        );
        result
    }
}

fn program_data(program: &Key) -> Key {
    sys::find_address(&[program], &UPGRADEABLE_LOADER)
        .expect("an address")
        .0
}

/// The payload of a message instruction: behind the tag, the header, two paths and their fields.
fn payload(data: &[u8]) -> &[u8] {
    let siblings = usize::from(data[1 + 221 + 4]);
    let second = 1 + 221 + 5 + 32 * siblings + 8 + 32 + 4 + 8;
    &data[second + 1 + 32 * usize::from(data[second])..]
}

struct Setup {
    vectors: Json,
    bank: Bank,
    init: Vec<u8>,
}

fn setup(scenario: &str) -> Setup {
    let vectors = Json::read("solana_v1.json");
    let deployment = find(&vectors, scenario).get("deployment").clone();
    let bank = Bank::new(vectors.get("addresses").get("program").array(), &deployment);
    let mut init = vec![tag::INIT];
    init.extend(params(&deployment));
    init.extend(keys(deployment.get("pin").get("keys")));
    Setup {
        vectors,
        bank,
        init,
    }
}

fn find<'a>(vectors: &'a Json, scenario: &str) -> &'a Json {
    vectors
        .get("scenarios")
        .list()
        .iter()
        .find(|row| row.get("name").text() == scenario)
        .expect("a scenario")
}

/// The instruction data of each step of a scenario, with its time and expected outcome.
fn steps(vectors: &Json, scenario: &str) -> Vec<(Vec<u8>, u64, String)> {
    let scenario = find(vectors, scenario);
    let instance = scenario.get("deployment").get("consensus_instance").array();
    let step = |step: &Json| {
        let outcome = step.get("expected").get("outcome").text().to_owned();
        (
            instruction(vectors, &instance, step),
            step.get("now_ms").number(),
            outcome,
        )
    };
    scenario.get("steps").list().iter().map(step).collect()
}

#[test]
fn every_scenario_runs_as_instructions() {
    let names: Vec<String> = Json::read("solana_v1.json")
        .get("scenarios")
        .list()
        .iter()
        .map(|scenario| scenario.get("name").text().to_owned())
        .collect();
    for name in names {
        let Setup {
            vectors,
            mut bank,
            init,
        } = setup(&name);
        let uses = bank.init_uses();
        if init.len() > 900 {
            bank.run_buffered(&uses, &init).expect("a deployment");
        } else {
            bank.run(&uses, &init).expect("a deployment");
        }
        for (index, (data, now_ms, expected)) in steps(&vectors, &name).into_iter().enumerate() {
            bank.now_ms = now_ms;
            let uses = bank.uses(&data);
            let before = bank.accounts.clone();
            let result = if index % 2 == 0 {
                bank.run(&uses, &data)
            } else {
                bank.run_buffered(&uses, &data)
            };
            let outcome = result.map_or_else(|error| format!("{error:?}"), |()| "ok".to_owned());
            assert_eq!(outcome, expected, "{name} step {index}");
            if result.is_err() {
                assert!(
                    bank.accounts == before,
                    "{name} step {index}: a refused instruction changed the ledger"
                );
            }
            let step = &find(&vectors, &name).get("steps").list()[index];
            let supply = step.get("state_after").get("total_supply").number();
            assert_eq!(bank.supply(), supply, "{name} step {index}");
            // The record of a refused instruction is that of an earlier one, or none.
            if let Some(record) = step.get("expected").find("record") {
                let place = if data[0] == tag::FINALIZE {
                    3
                } else {
                    uses.len() - 2
                };
                let stored = bank.get(&uses[place].key);
                assert_eq!(stored.owner, bank.program, "{name} step {index}");
                assert_eq!(stored.data, record.bytes(), "{name} step {index}");
            }
        }
    }
}

#[test]
fn initialization_checks_its_accounts() {
    let Setup { bank, init, .. } = setup("transfers");
    let attempt = |change: Change| {
        let mut copy = Bank {
            accounts: bank.accounts.clone(),
            ..bank
        };
        let (mut uses, mut data) = (copy.init_uses(), init.clone());
        change(&mut copy, &mut uses, &mut data);
        copy.run(&uses, &data)
    };
    assert_eq!(attempt(&|_, _, _| {}), Ok(()));
    assert_eq!(
        attempt(&|bank, uses, data| {
            bank.run(uses, data).expect("the first deployment");
        }),
        Err(Error::AlreadyInitialized)
    );
    // Lamports sent to the addresses beforehand do not block the deployment.
    let gifts = |bank: &mut Bank, _: &mut Vec<Use>, _: &mut Vec<u8>| {
        for key in [bank.route, bank.mint, metadata_account(&bank.mint)] {
            bank.accounts.insert(
                key,
                Stored {
                    owner: SYSTEM_PROGRAM,
                    lamports: 1,
                    data: Vec::new(),
                },
            );
        }
    };
    assert_eq!(attempt(&gifts), Ok(()));

    let upgradeable = |bank: &mut Bank, _: &mut Vec<Use>, _: &mut Vec<u8>| {
        let key = program_data(&bank.program);
        bank.accounts.get_mut(&key).expect("program data").data[12] = 1;
    };
    assert_eq!(attempt(&upgradeable), Err(Error::Upgradeable));
    let foreign_data = |bank: &mut Bank, uses: &mut Vec<Use>, _: &mut Vec<u8>| {
        bank.accounts.insert(
            [5; 32],
            Stored {
                owner: UPGRADEABLE_LOADER,
                lamports: 1,
                data: vec![0; 99],
            },
        );
        uses[4].key = [5; 32];
    };
    assert_eq!(attempt(&foreign_data), Err(Error::BadAccount));
    assert_eq!(
        attempt(&|_, uses, _| uses[3].key = [6; 32]),
        Err(REFUSED),
        "metadata of another mint"
    );
    for index in [1, 2, 5, 6, 7] {
        assert_eq!(
            attempt(&|_, uses, _| uses[index].key = [6; 32]),
            Err(Error::BadAccount),
            "account {index}"
        );
    }
    assert_eq!(
        attempt(&|_, uses, _| uses[0].signer = false),
        Err(Error::BadAccount)
    );
    assert_eq!(
        attempt(&|_, uses, _| {
            uses.pop();
        }),
        Err(Error::BadAccount)
    );
    assert_eq!(
        attempt(&|_, _, data| data[70] ^= 1),
        Err(Error::BadAccount),
        "parameters of another address"
    );
    assert_eq!(
        attempt(&|_, _, data| {
            data.pop();
        }),
        Err(Error::BadCommittee)
    );
    assert_eq!(
        attempt(&|_, _, data| data.truncate(100)),
        Err(Error::BadInstruction)
    );
}

/// A deployed route of the `transfers` scenario whose first certificate is stored, and the
/// instruction that mints its first transfer.
fn minting() -> (Bank, Vec<u8>, Key) {
    let Setup {
        vectors,
        mut bank,
        init,
    } = setup("transfers");
    bank.run(&bank.init_uses(), &init).expect("a deployment");
    let steps = steps(&vectors, "transfers");
    bank.now_ms = steps[1].1;
    bank.run(&bank.uses(&steps[1].0), &steps[1].0)
        .expect("a certificate");
    let mint = steps[3].0.clone();
    let wallet = payload(&mint)[96..128].try_into().expect("a wallet");
    (bank, mint, wallet)
}

#[test]
fn a_transfer_mints_only_through_its_own_accounts() {
    let (bank, data, wallet) = minting();
    let copy = || Bank {
        accounts: bank.accounts.clone(),
        ..bank
    };
    let uses = bank.uses(&data);
    let attempt = |index: usize, key: Key| {
        let mut changed = uses.clone();
        changed[index].key = key;
        copy().run(&changed, &data)
    };
    assert_eq!(copy().run(&uses, &data), Ok(()));
    assert_eq!(attempt(1, STRANGER), Err(Error::BadAccount), "route");
    assert_eq!(
        attempt(2, bank.inbound(&[0; 8])),
        Err(Error::BadAccount),
        "another account of the program as the checkpoint"
    );
    assert_eq!(
        attempt(3, bank.inbound(&1_u64.to_be_bytes())),
        Err(Error::BadAccount),
        "record of another nonce"
    );
    assert_eq!(attempt(4, [7; 32]), Err(Error::BadAccount), "mint");
    assert_eq!(
        attempt(5, token_account(&STRANGER, &bank.mint)),
        Err(REFUSED),
        "token account of another wallet"
    );
    assert_eq!(attempt(6, STRANGER), Err(Error::BadAccount), "wallet");
    for index in 7..10 {
        assert_eq!(
            attempt(index, [7; 32]),
            Err(Error::BadAccount),
            "program {index}"
        );
    }
    let other = {
        let mut changed = uses.clone();
        changed[5].key = token_account(&STRANGER, &bank.mint);
        changed[6].key = STRANGER;
        copy().run(&changed, &data)
    };
    assert_eq!(
        other,
        Err(Error::BadAccount),
        "another wallet with its own token account"
    );

    // The first eight bytes and the owner decide what an account is: a buffer that holds a copy of
    // the route is no route.
    let mut forged = copy();
    let state = forged.get(&bank.route).data;
    let mut write = vec![tag::WRITE_BUFFER, 0];
    write.extend(u16::try_from(state.len()).expect("short").to_be_bytes());
    write.extend([0, 0]);
    write.extend(&state);
    let buffer = bank.buffer(&PAYER, 0);
    forged
        .run(
            &[payer(PAYER), writable(buffer), readonly(SYSTEM_PROGRAM)],
            &write,
        )
        .expect("a buffer");
    let mut changed = uses;
    changed[1].key = buffer;
    assert!(forged.run(&changed, &data).is_err());
    let certificate = [&[tag::SUBMIT][..], &[0; 817]].concat();
    let mut changed = bank.uses(&certificate);
    changed[1].key = buffer;
    assert_eq!(
        forged.run(&changed, &certificate),
        Err(Error::NotInitialized)
    );

    let mut spent = copy();
    spent.run(&spent.uses(&data), &data).expect("a mint");
    assert_eq!(
        (spent.supply(), spent.balance(&wallet)),
        (1_000_000_000, 1_000_000_000)
    );
    assert_eq!(
        spent.run(&spent.uses(&data), &data),
        Err(Error::AlreadyConsumed)
    );
}

#[test]
fn a_burn_leaves_a_record_for_taira() {
    let (mut bank, data, wallet) = minting();
    bank.run(&bank.uses(&data), &data).expect("a mint");
    let burn = |amount: u64, nonce: u64, recipient: &[u8]| {
        [
            &[tag::TRANSFER_TO_TAIRA][..],
            &amount.to_be_bytes(),
            &nonce.to_be_bytes(),
            recipient,
        ]
        .concat()
    };
    let recipient = b"taira-account";
    let uses = bank.burn_uses(wallet, 0);
    let mut unsigned = uses.clone();
    unsigned[1].signer = false;
    assert_eq!(
        bank.run(&unsigned, &burn(1, 0, recipient)),
        Err(Error::BadAccount)
    );
    assert_eq!(
        bank.run(&bank.burn_uses(STRANGER, 0), &burn(1, 0, recipient)),
        Err(Error::BadAccount),
        "no token account"
    );
    let mut foreign = bank.burn_uses(STRANGER, 0);
    foreign[4] = uses[4];
    assert_eq!(
        bank.run(&foreign, &burn(1, 0, recipient)),
        Err(Error::BadAccount),
        "tokens of another wallet"
    );
    assert_eq!(
        bank.run(&uses, &burn(0, 0, recipient)),
        Err(Error::BadAmount)
    );
    assert_eq!(bank.run(&uses, &burn(1, 0, b"")), Err(Error::BadRecipient));
    let long = [1; 1025];
    assert_eq!(
        bank.run(&uses, &burn(1, 0, &long)),
        Err(Error::BadRecipient)
    );
    let last = bank.burn_uses(wallet, u64::MAX);
    assert_eq!(
        bank.run(&last, &burn(1, u64::MAX, recipient)),
        Err(Error::BadNonce)
    );
    assert_eq!(
        bank.run(&bank.burn_uses(wallet, 1), &burn(1, 0, recipient)),
        Err(Error::BadAccount),
        "record of another nonce"
    );
    let mut stolen = uses.clone();
    stolen[5].key = bank.record(&STRANGER, 0);
    assert_eq!(
        bank.run(&stolen, &burn(1, 0, recipient)),
        Err(Error::BadAccount),
        "record of another owner"
    );
    assert_eq!(
        bank.run(&uses, &burn(1_000_000_001, 0, recipient)),
        Err(REFUSED),
        "more than the balance"
    );

    sys::take_log();
    assert_eq!(bank.run(&uses, &burn(400, 0, recipient)), Ok(()));
    let event = sys::take_log().pop().expect("an event");
    assert_eq!(event[0], b"SccpTransferToTaira");
    assert_eq!(
        (bank.supply(), bank.balance(&wallet)),
        (999_999_600, 999_999_600)
    );
    let record = bank.get(&bank.record(&wallet, 0));
    assert_eq!(record.owner, bank.program);
    let (head, body) = record.data.split_at(48);
    let time = bank.now_ms.to_be_bytes();
    assert_eq!(head, [&BURN[..], &bank.route, &time].concat());
    let (id, payload) = body.split_at(32);
    assert_eq!(id, message_id(&[0xa1; 32], payload, false));
    assert_eq!((event[1].as_slice(), event[4].as_slice()), (id, payload));
    assert_eq!(payload[40..56], 400_u128.to_be_bytes());
    assert_eq!(payload[59..91], wallet);

    // An owner uses a nonce once, in any order, and the largest record needs a buffer.
    assert_eq!(
        bank.run(&uses, &burn(1, 0, recipient)),
        Err(Error::BadNonce)
    );
    assert_eq!(
        bank.run(&bank.burn_uses(wallet, 9), &burn(1, 9, recipient)),
        Ok(())
    );
    let mut own = bank.burn_uses(wallet, 1);
    let large = burn(600, 1, &[2; 1024]);
    assert_eq!(
        bank.run_buffered(&own, &large),
        Err(Error::BadAccount),
        "a signer who does not control the buffer"
    );
    own[0].key = wallet;
    let funds = bank.get(&PAYER);
    bank.accounts.insert(wallet, funds);
    assert_eq!(bank.run_buffered_by(wallet, &own, &large), Ok(()));
    assert_eq!(
        bank.get(&bank.record(&wallet, 0)),
        record,
        "a record never changes"
    );
}

/// A nonce has one record, whether the address already held lamports or not, and a void of a stopped
/// route cannot replace a mint.
#[test]
fn a_nonce_ends_in_one_record() {
    let (mut bank, data, _) = minting();
    let record = bank.inbound(&[0; 8]);
    let gift = Stored {
        owner: SYSTEM_PROGRAM,
        lamports: 1,
        data: Vec::new(),
    };
    bank.accounts.insert(record, gift);
    bank.run(&bank.uses(&data), &data).expect("a mint");
    let minted = bank.get(&record);
    assert!(minted.data.starts_with(MINT));

    let void = |nonce: u64| [&[tag::VOID_FROZEN][..], &nonce.to_be_bytes()].concat();
    let run = |bank: &mut Bank, data: &[u8]| bank.run(&bank.uses(data), data);
    assert_eq!(run(&mut bank, &void(5)), Err(Error::NotFrozen));
    bank.now_ms += 100 * 86_400_000;
    assert_eq!(run(&mut bank, &void(0)), Err(Error::AlreadyConsumed));
    assert_eq!(run(&mut bank, &void(5)), Ok(()));
    assert_eq!(run(&mut bank, &void(5)), Err(Error::AlreadyConsumed));
    assert_eq!(bank.get(&record), minted);
    let voided = bank.get(&bank.inbound(&5_u64.to_be_bytes())).data;
    let (time, nonce) = (bank.now_ms.to_be_bytes(), 5_u64.to_be_bytes());
    let expected = [&VOID[..], &bank.route, &time, &nonce, &[0; 32]].concat();
    assert_eq!(voided, expected);
    for bad in [&void(6)[..8], &[void(6), vec![0]].concat()] {
        assert_eq!(
            bank.run(&bank.uses(&void(6)), bad),
            Err(Error::BadInstruction)
        );
    }
}

/// Every certificate can be read from the ledger, so no other program may pass one on.
#[test]
fn certificates_and_buffers_come_from_the_transaction() {
    let (mut bank, mint, _) = minting();
    let steps = steps(&Json::read("solana_v1.json"), "transfers");
    let buffer = [
        payer(PAYER),
        writable(bank.buffer(&PAYER, 3)),
        readonly(SYSTEM_PROGRAM),
    ];
    bank.top_level = false;
    assert_eq!(
        bank.run(&bank.uses(&steps[1].0), &steps[1].0),
        Err(Error::NotTopLevel)
    );
    assert_eq!(
        bank.run(&buffer, &[tag::WRITE_BUFFER, 3, 0, 1, 0, 0, 1]),
        Err(Error::NotTopLevel)
    );
    assert_eq!(bank.run(&bank.uses(&mint), &mint), Ok(()));
}

#[test]
fn buffers_belong_to_their_authority() {
    let (mut bank, data, _) = minting();
    let buffer = bank.buffer(&PAYER, 3);
    let write = |offset: u16, bytes: &[u8]| {
        [
            &[tag::WRITE_BUFFER, 3, 0, 8][..],
            &offset.to_be_bytes(),
            bytes,
        ]
        .concat()
    };
    let uses = [payer(PAYER), writable(buffer), readonly(SYSTEM_PROGRAM)];
    assert_eq!(
        bank.run(&uses, &write(4, &[1; 5])),
        Err(Error::BadInstruction),
        "past the end"
    );
    assert_eq!(bank.run(&uses, &write(0, &data[..8])), Ok(()));
    assert_eq!(
        bank.run(
            &uses,
            &[&[tag::WRITE_BUFFER, 3, 0, 9, 0, 0][..], &[1]].concat()
        ),
        Err(Error::BadAccount),
        "length"
    );
    let stranger = [payer(STRANGER), writable(buffer), readonly(SYSTEM_PROGRAM)];
    assert_eq!(
        bank.run(&stranger, &write(0, &[9; 8])),
        Err(Error::BadAccount)
    );
    assert_eq!(
        bank.run(
            &[payer(STRANGER), writable(buffer)],
            &[tag::CLOSE_BUFFER, 3]
        ),
        Err(Error::BadAccount)
    );
    assert_eq!(
        bank.run(&[signer(STRANGER), readonly(buffer)], &[tag::RUN_BUFFER, 3]),
        Err(Error::BadAccount)
    );
    let mut unsigned = signer(PAYER);
    unsigned.signer = false;
    assert_eq!(
        bank.run(&[unsigned, readonly(buffer)], &[tag::RUN_BUFFER, 3]),
        Err(Error::BadAccount)
    );
    assert_eq!(
        bank.run(
            &[signer(PAYER), readonly(buffer), readonly(buffer)],
            &[tag::RUN_BUFFER, 3]
        ),
        Err(Error::BadAccount),
        "the buffer as an account of its own instruction"
    );
    // A buffer cannot hold another buffer instruction.
    assert_eq!(
        bank.run(&uses, &write(0, &[tag::RUN_BUFFER, 3, 0, 0, 0, 0, 0, 0])),
        Ok(())
    );
    assert_eq!(
        bank.run(&[signer(PAYER), readonly(buffer)], &[tag::RUN_BUFFER, 3]),
        Err(Error::BadInstruction)
    );
    assert_eq!(
        bank.run(&[payer(PAYER), writable(buffer)], &[tag::CLOSE_BUFFER, 3]),
        Ok(())
    );
    assert_eq!(bank.run(&[], &[]), Err(Error::BadInstruction));
    assert_eq!(bank.run(&[], &[99]), Err(Error::BadInstruction));
}

/// A certificate for the usual four validators fits one 1232-byte transaction.
#[test]
fn a_certificate_fits_one_transaction() {
    let vectors = Json::read("solana_v1.json");
    let entry = vectors
        .get("certificates")
        .object()
        .values()
        .next()
        .expect("a certificate");
    let data = 1 + certificate(&[0x77; 32], entry, entry.get("signature")).len();
    // Signature list, message header, six account keys (payer, route, checkpoint, system program,
    // program, compute budget), block hash, and two instructions: a compute unit limit of 5 bytes
    // and the certificate with its four accounts.
    let transaction = 1 + 64 + 3 + 1 + 6 * 32 + 32 + 1 + (1 + 1 + 1 + 5) + (1 + 1 + 4 + 2 + data);
    assert_eq!((data, transaction), (818, 1128));
}
