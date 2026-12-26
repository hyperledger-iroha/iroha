//! The civic network kept up for the wallet's end-to-end script
//! (`scripts/e2e/parliament-local-lifecycle.mjs` in the wallet repository).
//!
//! The two sides share one private directory:
//!
//! - `accounts.json`, script to network: `{"funded": [account, ..], "court": account}`. Account
//!   IDs only. Anything else in the file is refused, so a key can never enter this process.
//! - `network.json`, network to script, once every validator serves the funded accounts:
//!   `{"chainId", "networkPrefix", "networkId", "toriiUrls"}`.
//! - `stop`, script to network: shut down.

use std::{
    fs,
    io::Write as _,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use eyre::{Result, WrapErr as _, ensure, eyre};
use iroha::{
    blocking::Client,
    client::{AccountTransactionDraft, FeeQuoteRequest},
    data_model::prelude::*,
};
use iroha_data_model::{NetworkId, account::address::ChainDiscriminantGuard};
use iroha_model_base::metadata::Metadata;
use norito::{json, json::Value};

use crate::civic_network::{
    self, CHAIN_ID, CITIZENSHIP_BOND, CivicNetwork, FOUNDER_FUNDS, NETWORK_PREFIX, Pace, Person,
    VALIDATORS, fee, number,
};

/// Names the shared directory and selects the stay-up mode.
pub const DIRECTORY_ENV: &str = "IROHA_CIVIC_LOCALNET_DIR";
/// Optional limit in seconds on how long the network stays up.
const LIFETIME_ENV: &str = "IROHA_CIVIC_LOCALNET_MAX_SECS";
const LIFETIME: Duration = Duration::from_hours(2);
/// How long the network waits for `accounts.json`.
const ACCOUNTS_WAIT: Duration = Duration::from_mins(30);
/// How long the chain may stand still before the network counts as broken.
const STALL: Duration = Duration::from_mins(5);
const POLL: Duration = Duration::from_millis(250);

/// Fast enough for a person at the wallet, slow enough to review, sign and vote.
///
/// The wallet proposes to start in the middle of the allowed range, which is about 125 blocks
/// away, and to vote for the longest window.
const PACE: Pace = Pace {
    block_cadence: Duration::from_secs(1),
    notice_blocks: 10,
    window_blocks: 240,
    conviction_step_blocks: 100,
};

/// The accounts that genesis funds.
#[derive(Debug, PartialEq, Eq)]
struct Accounts {
    funded: Vec<AccountId>,
    court: AccountId,
}

impl Accounts {
    fn parse(json: &str) -> Result<Self> {
        const MOST: usize = 16;

        let file: Value = norito::json::from_str(json).wrap_err("accounts.json is not JSON")?;
        let fields = file
            .as_object()
            .filter(|fields| {
                fields.len() == 2 && fields.contains_key("funded") && fields.contains_key("court")
            })
            .ok_or_else(|| eyre!("accounts.json must have exactly `funded` and `court`"))?;
        // An account ID carries the prefix of its network.
        let _network = ChainDiscriminantGuard::enter(NETWORK_PREFIX);
        let account = |value: &Value| {
            let id = value
                .as_str()
                .ok_or_else(|| eyre!("accounts.json must hold account IDs"))?;
            // Do not repeat the text: it could be something that should not be here.
            AccountId::parse_encoded(id)
                .map_err(|_| eyre!("accounts.json holds something that is no account ID"))
        };
        let funded = fields["funded"]
            .as_array()
            .filter(|accounts| (1..=MOST).contains(&accounts.len()))
            .ok_or_else(|| eyre!("`funded` must list 1 to {MOST} accounts"))?
            .iter()
            .map(account)
            .collect::<Result<Vec<_>>>()?;
        let court = account(&fields["court"])?;
        ensure!(
            funded
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                == funded.len(),
            "`funded` names an account twice"
        );
        ensure!(funded.contains(&court), "`court` must be one of `funded`");
        Ok(Self { funded, court })
    }
}

/// Write the whole file under another name first, so that a reader never sees a part of it.
fn publish(directory: &Path, name: &str, value: &Value) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(norito::json::to_string_pretty(value)?.as_bytes())?;
    file.write_all(b"\n")?;
    file.as_file().sync_all()?;
    file.persist(directory.join(name))
        .wrap_err_with(|| format!("publish {name}"))?;
    Ok(())
}

/// Found the network for the accounts in `directory`, and keep it up until the script is done.
///
/// # Errors
/// Fails when the directory still holds an earlier run, when the accounts are malformed, when the
/// network does not start or stops, and when a validator survives the shutdown.
pub fn serve(directory: &Path) -> Result<()> {
    let lifetime = match std::env::var(LIFETIME_ENV) {
        Ok(seconds) => Duration::from_secs(
            seconds
                .parse()
                .wrap_err_with(|| format!("{LIFETIME_ENV} must be whole seconds"))?,
        ),
        Err(_) => LIFETIME,
    };
    let [accounts, network, stop] =
        ["accounts.json", "network.json", "stop"].map(|name| directory.join(name));
    ensure!(
        directory.is_dir(),
        "{} is no directory",
        directory.display()
    );
    for left_over in [&network, &stop] {
        ensure!(
            !left_over.exists(),
            "{} is left from an earlier run; use a fresh directory",
            left_over.display()
        );
    }

    eprintln!("civic localnet: waiting for {}", accounts.display());
    let deadline = Instant::now() + ACCOUNTS_WAIT;
    while !accounts.exists() {
        if stop.exists() {
            return Ok(());
        }
        ensure!(Instant::now() < deadline, "accounts.json did not appear");
        std::thread::sleep(POLL);
    }
    let accounts = Accounts::parse(&fs::read_to_string(&accounts)?)?;

    let builder = civic_network::builder(PACE, &accounts.funded, &accounts.court)?;
    let civic = CivicNetwork::start(builder, "civic_localnet")?
        .ok_or_else(|| eyre!("this host does not let the validators open sockets"))?;
    let processes = civic.process_ids();
    let served = stay_up(&civic, &accounts, directory, &stop, lifetime);
    // Whatever happened, nobody may use an address of a network that is going away.
    let withdrawn = match fs::remove_file(&network) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    };
    civic.shutdown();
    served?;
    withdrawn.wrap_err("withdraw network.json")?;
    for process in processes {
        let process = process.ok_or_else(|| eyre!("a validator had no process"))?;
        ensure!(!is_alive(process)?, "validator process {process} survived");
    }
    eprintln!("civic localnet: all validators have stopped");
    Ok(())
}

/// Whether a process with this ID exists.
fn is_alive(process: u32) -> Result<bool> {
    let process = rustix::process::Pid::from_raw(i32::try_from(process)?)
        .ok_or_else(|| eyre!("a process ID is zero"))?;
    match rustix::process::test_kill_process(process) {
        Ok(()) => Ok(true),
        Err(rustix::io::Errno::SRCH) => Ok(false),
        Err(error) => Err(error).wrap_err("look for a validator process"),
    }
}

/// Publish the network once it serves the accounts, and make blocks until `stop` appears.
fn stay_up(
    civic: &CivicNetwork,
    accounts: &Accounts,
    directory: &Path,
    stop: &Path,
    lifetime: Duration,
) -> Result<()> {
    let xor = civic_network::xor()?;
    for peer in 0..VALIDATORS {
        for account in &accounts.funded {
            let balance = civic.balance(peer, &xor, account)?;
            ensure!(
                balance == Quantity::from(FOUNDER_FUNDS),
                "validator {peer} funds an account with {balance}"
            );
        }
    }
    let finished = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let beat = scope.spawn(|| beat(&civic.founder(), &finished));
        let served = (|| -> Result<()> {
            publish(
                directory,
                "network.json",
                &json!({
                    "chainId": CHAIN_ID,
                    "networkPrefix": NETWORK_PREFIX,
                    "networkId": (civic.network_id().to_string()),
                    "toriiUrls": (civic
                        .peers()
                        .iter()
                        .map(iroha_test_network::NetworkPeer::torii_url)
                        .collect::<Vec<_>>()),
                }),
            )?;
            eprintln!(
                "civic localnet: ready; create {} to stop it",
                stop.display()
            );
            let deadline = Instant::now() + lifetime;
            let mut newest = (civic.height()?, Instant::now());
            while !stop.exists() {
                ensure!(
                    Instant::now() < deadline,
                    "nobody stopped the network within {lifetime:?}"
                );
                ensure!(
                    civic
                        .peers()
                        .iter()
                        .all(iroha_test_network::NetworkPeer::is_running),
                    "a validator stopped by itself"
                );
                ensure!(!beat.is_finished(), "the network takes no more blocks");
                // A busy validator can miss one question; a standing chain is what matters.
                if let Ok(height) = civic.height()
                    && height > newest.0
                {
                    newest = (height, Instant::now());
                }
                ensure!(
                    newest.1.elapsed() < STALL,
                    "the chain stands still at height {}",
                    newest.0
                );
                std::thread::sleep(POLL);
            }
            Ok(())
        })();
        finished.store(true, Ordering::Relaxed);
        let beaten = beat
            .join()
            .map_err(|_| eyre!("the thread that makes blocks panicked"))?;
        // If no block could be made, that is the reason for everything else.
        beaten.and(served)
    })
}

/// Keep at most one heartbeat in flight. A quiet chain makes no blocks, but a backlog
/// can consume the entire voting window before the wallet's ballot is processed.
fn beat(client: &Client, finished: &AtomicBool) -> Result<()> {
    let account = client.account_client();
    let draft = |entry: u64| {
        account.prepare_transaction(AccountTransactionDraft::new(
            [Log::new(
                Level::DEBUG,
                format!("civic localnet: beat {entry:020}"),
            )],
            fee(),
            Metadata::default(),
        ))
    };
    // Every entry has the same size, so one quote covers them all.
    let quote = client
        .quote_fees(FeeQuoteRequest::AccountSignature {
            payload: &draft(0)?,
        })
        .wrap_err("quote the fee of a log entry")?
        .intent;
    let mut last_success = Instant::now();
    let mut entry = 0_u64;
    while !finished.load(Ordering::Relaxed) {
        let started = Instant::now();
        entry += 1;
        let mut payload = draft(entry)?;
        payload.fee_payment = quote.clone();
        match client.submit_transaction_and_wait(&account.sign_transaction(payload)?) {
            Ok(_) => last_success = Instant::now(),
            // A full queue or a slow answer passes. A chain that takes nothing for long does not.
            Err(error) if last_success.elapsed() < STALL => {
                eprintln!("civic localnet: a log entry was not taken: {error:#}");
            }
            Err(error) => return Err(error).wrap_err("the network takes no more transactions"),
        }
        std::thread::sleep(PACE.block_cadence.saturating_sub(started.elapsed()));
    }
    Ok(())
}

/// Play the part of the script against [`serve`].
///
/// # Errors
/// Fails when the network does not give a wallet what it needs, or does not stop when asked.
pub fn check_itself() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let server = std::thread::spawn({
        let directory = directory.path().to_owned();
        move || serve(&directory)
    });
    let checked = play_the_script(directory.path(), &server);
    fs::write(directory.path().join("stop"), "")?;
    let network = server
        .join()
        .map_err(|_| eyre!("the network thread panicked"))?;
    // A network that failed explains why the checks did.
    network?;
    checked?;
    ensure!(
        !directory.path().join("network.json").exists(),
        "network.json outlived the network"
    );
    Ok(())
}

fn play_the_script(directory: &Path, server: &std::thread::JoinHandle<Result<()>>) -> Result<()> {
    let family = Family::new()?;
    publish(
        directory,
        "accounts.json",
        &json!({
            "funded": [
                (family.alice.address()?),
                (family.bob.address()?),
                (family.judge.address()?),
            ],
            "court": (family.judge.address()?),
        }),
    )?;
    let deadline = Instant::now() + Duration::from_mins(40);
    let network = loop {
        // The name appears only with the whole content.
        if let Ok(network) = fs::read_to_string(directory.join("network.json")) {
            break norito::json::from_str::<Value>(&network)?;
        }
        ensure!(
            !server.is_finished(),
            "the network ended before it was ready"
        );
        ensure!(Instant::now() < deadline, "network.json did not appear");
        std::thread::sleep(POLL);
    };
    ensure!(
        network["chainId"].as_str() == Some(CHAIN_ID)
            && network["networkPrefix"].as_u64() == Some(u64::from(NETWORK_PREFIX)),
        "the network has another identity: {network:?}"
    );
    let torii = network["toriiUrls"]
        .as_array()
        .ok_or_else(|| eyre!("no toriiUrls"))?
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    ensure!(
        torii.len() == VALIDATORS && torii.iter().all(|url| url.starts_with("http://127.0.0.1:")),
        "the validators listen on {torii:?}"
    );
    let wallet = Wallet {
        network_id: network["networkId"]
            .as_str()
            .ok_or_else(|| eyre!("no networkId"))?
            .parse()
            .map_err(|error| eyre!("networkId: {error}"))?,
        runtime: tokio::runtime::Runtime::new()?,
        http: integration_tests::http::client(),
    };
    for torii in &torii {
        wallet.recognizes(torii)?;
        wallet.serves(torii, &family)?;
    }

    // Blocks come although nobody sends anything.
    let height = || -> Result<u64> {
        let referenda = wallet.read(torii[0], "/v1/gov/referenda", Some(&family.alice))?;
        number(&referenda["clock"]["current_height"])
    };
    let first = height()?;
    let started = Instant::now();
    while height()? < first + 20 {
        ensure!(started.elapsed() < STALL, "the chain stands still");
        std::thread::sleep(POLL);
    }
    eprintln!(
        "civic localnet: 20 blocks took {:.1} s",
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

/// The people of the script.
struct Family {
    alice: Person,
    bob: Person,
    judge: Person,
    /// Has a wallet, and no account on the ledger.
    newcomer: Person,
}

impl Family {
    fn new() -> Result<Self> {
        Ok(Self {
            alice: Person::new("wallet-alice")?,
            bob: Person::new("wallet-bob")?,
            judge: Person::new("wallet-judge")?,
            newcomer: Person::new("wallet-newcomer")?,
        })
    }
}

/// Asks what the wallet asks.
struct Wallet {
    network_id: NetworkId,
    runtime: tokio::runtime::Runtime,
    http: reqwest::Client,
}

impl Wallet {
    fn get(&self, torii: &str, target: &str, signer: Option<&Person>) -> Result<(u16, Value)> {
        self.runtime.block_on(civic_network::fetch(
            &self.http,
            torii,
            &self.network_id,
            target,
            signer,
        ))
    }

    fn read(&self, torii: &str, target: &str, signer: Option<&Person>) -> Result<Value> {
        let (status, answer) = self.get(torii, target, signer)?;
        ensure!(
            status == 200,
            "{target} answered {status}: {}",
            norito::json::to_string(&answer)?
        );
        Ok(answer)
    }

    /// What the wallet checks before it offers to sign anything.
    fn recognizes(&self, torii: &str) -> Result<()> {
        let id = self.network_id.to_string();
        let identity = self.read(torii, "/v1/accounts/capabilities", None)?;
        ensure!(
            identity["network_id"].as_str() == Some(id.as_str()),
            "the public identity is {:?}",
            identity["network_id"]
        );
        let genesis = self.read(torii, "/v1/explorer/blocks/1", None)?;
        ensure!(
            genesis["height"].as_u64() == Some(1)
                && genesis["prev_block_hash"].is_null()
                && genesis["hash"].as_str() == Some(id.as_str()),
            "the genesis block is {}",
            norito::json::to_string(&genesis)?
        );
        let openapi = self.read(torii, "/openapi.json", None)?;
        for (method, path) in [
            ("get", "/v1/gov/citizenship/release"),
            ("get", "/v1/gov/parliament/attempts"),
            ("get", "/v1/gov/referenda"),
            ("get", "/v1/gov/court/disputes"),
            ("get", "/v1/gov/escrows"),
            ("get", "/v1/gov/escrows/{escrow_id}"),
            ("post", "/v1/fees/quote"),
            ("post", "/v1/pipeline/transactions"),
            ("get", "/v1/pipeline/transactions/status"),
            ("get", "/v1/explorer/transactions/{hash}"),
            ("get", "/v1/explorer/blocks/{identifier}"),
        ] {
            ensure!(
                openapi["paths"][path][method].is_object(),
                "openapi.json does not list {method} {path}"
            );
        }
        Ok(())
    }

    /// Every person must find what genesis promised, and no more.
    fn serves(&self, torii: &str, family: &Family) -> Result<()> {
        let id = self.network_id.to_string();
        let xor = civic_network::xor()?.to_string();
        let capabilities = self.read(torii, "/v1/gov/capabilities", Some(&family.alice))?;
        ensure!(
            capabilities["network_id"].as_str() == Some(id.as_str())
                && capabilities["citizenship_asset_id"].as_str() == Some(xor.as_str())
                && capabilities["citizenship_bond_amount"].as_str()
                    == Some(CITIZENSHIP_BOND.to_string().as_str()),
            "the governance capabilities are {}",
            norito::json::to_string(&capabilities)?
        );
        for person in [&family.alice, &family.bob, &family.judge] {
            let target = format!("/v1/accounts/{}/assets", person.address()?);
            let assets = norito::json::to_string(&self.read(torii, &target, Some(person))?)?;
            ensure!(
                assets.contains(&FOUNDER_FUNDS.to_string()),
                "a wallet account is not funded: {assets}"
            );
            let referenda = self.read(torii, "/v1/gov/referenda", Some(person))?;
            ensure!(
                referenda["creation"]["refusal"].as_str() == Some("CITIZENSHIP_REQUIRED"),
                "citizen referenda are not active: {}",
                norito::json::to_string(&referenda)?
            );
        }
        let docket = "/v1/gov/court/disputes";
        let (status, _) = self.get(torii, docket, Some(&family.alice))?;
        ensure!(status == 403, "the docket answered {status} to a stranger");
        self.read(torii, docket, Some(&family.judge))?;
        // Genesis knows nobody but the listed accounts, and the wallet tells such a person so.
        let (status, answer) = self.get(torii, "/v1/gov/referenda", Some(&family.newcomer))?;
        ensure!(
            status == 403 && answer["code"].as_str() == Some("canonical_account_not_registered"),
            "an account that is not on the ledger got {status} {}",
            norito::json::to_string(&answer)?
        );
        Ok(())
    }
}

#[test]
fn accounts_file_holds_account_ids_and_nothing_else() -> Result<()> {
    let [alice, judge] = [Person::new("wallet-alice")?, Person::new("wallet-judge")?];
    let [a, j] = [alice.address()?, judge.address()?];
    let accounts = Accounts::parse(&format!(r#"{{"funded":["{a}","{j}"],"court":"{j}"}}"#))?;
    assert_eq!(
        accounts.funded,
        [alice.account.clone(), judge.account.clone()]
    );
    assert_eq!(accounts.court, judge.account);
    let elsewhere = alice
        .account
        .to_i105_for_discriminant(NETWORK_PREFIX + 1)
        .map_err(|error| eyre!("{error}"))?;
    for refused in [
        "[]".to_owned(),
        format!(r#"{{"funded":["{a}"]}}"#),
        format!(r#"{{"funded":[],"court":"{a}"}}"#),
        format!(r#"{{"funded":["{a}"],"court":"{j}"}}"#),
        format!(r#"{{"funded":["{a}","{a}"],"court":"{a}"}}"#),
        format!(r#"{{"funded":["{elsewhere}"],"court":"{elsewhere}"}}"#),
        format!(r#"{{"funded":["{a}"],"court":"{a}","privateKey":"00"}}"#),
        format!(r#"{{"funded":[{{"id":"{a}","privateKey":"00"}}],"court":"{a}"}}"#),
    ] {
        assert!(Accounts::parse(&refused).is_err(), "accepted {refused}");
    }
    let error = Accounts::parse(r#"{"funded":["deadbeef"],"court":"deadbeef"}"#)
        .expect_err("a hexadecimal string is no account ID");
    assert!(!format!("{error:?}").contains("deadbeef"), "{error:?}");
    Ok(())
}
