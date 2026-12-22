//! Live TON-testnet check of the light-client freshness rule across real validator rounds
//! (`specs/sccp.md` §4.13). Ignored by default: it reads public TON testnet liteservers for up to
//! `SCCP_LIVE_MAX_S` seconds (default 9000).
//!
//! It bootstraps from the newest key block exactly as core applies `InitializeLightClient`, then
//! every `SCCP_LIVE_POLL_S` seconds (default 60) builds the keeper's advance and applies it with
//! the compiled verifier at the wall clock (Taira's block time), and again six hours later (a
//! stalled Taira inside the extension). It passes after `SCCP_LIVE_SWITCHES` (default 2) new key
//! blocks. After the bootstrap and after each new key block it builds the account-state proof of
//! `SCCP_LIVE_WALLET` (an active v5r1 wallet, `0:<hex>`) the way deploy observes a wallet, and
//! verifies it; `SCCP_LIVE_INACTIVE` (`0:<hex>`) names an address without an account. The
//! bootstrap must verify one millisecond before its epoch's shared stale time and be refused at
//! it.
//!
//! Every accepted frame is written to `SCCP_LIVE_DIR` (`000-bootstrap.bin`, `NNN-advance.bin`)
//! with its Taira clock. A rerun with the same directory replays them first, so an interrupted
//! run resumes from its last accepted head. Polls that find no new key block are idle, not
//! failures; 30 failed polls in a row (any other error) or the deadline end the run. A refused account observation is logged, its proof
//! is kept there as `observe-<seconds>-<account>.json`, and the rounds go on; the test fails
//! at the end when any observation was refused.
//!
//! ```text
//! SCCP_LIVE_DIR=<dir> SCCP_LIVE_WALLET=0:<hex> SCCP_LIVE_INACTIVE=0:<hex> \
//!   <test binary> --ignored --nocapture --test-threads 1 ton_testnet_light_client_crosses_real_rounds
//! ```

use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use iroha_config::parameters::actual::SccpLightClientKeeper;
use iroha_data_model::{
    bridge::SccpNetworkV1,
    sccp::light_client::{SccpLcAdvanceBytesV1, SccpLcBootstrapV1, SccpLightClientParamsV1},
};
use iroha_sccp::light_client::{
    self, SccpLcError,
    profile::{SccpChainProfilesV1, TON_TESTNET_V2},
    ton::wallet_state::verify_wallet_state,
};
use iroha_sccp_rpc::{
    FailoverPolicy,
    builders::{
        AdvanceBudgetV1, BuildError, LightClientReplayV1, SourceChainBuilder,
        TairaLightClientView, ton::TonBuilder,
    },
    ton::{LiteClient, LiteClientConfig, LiteServerSet},
};

const NETWORK: SccpNetworkV1 = SccpNetworkV1::TonTestnet;
/// TON testnet v5r1 `wallet_id`.
const WALLET_ID: u32 = 0x7FFF_FFFD;
const STALLED_MS: u64 = 6 * 3_600_000;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .map_or(default, |value| value.parse().expect(name))
}

fn account(name: &str) -> Option<[u8; 32]> {
    let value = std::env::var(name).ok()?;
    let hex = value.strip_prefix("0:").expect("a raw 0:<hex> address");
    let mut out = [0; 32];
    hex::decode_to_slice(hex, &mut out).expect("32-byte hex address");
    Some(out)
}

fn lite() -> LiteClient {
    LiteClient::new(
        LiteServerSet::compiled_defaults(NETWORK).expect("compiled testnet liteservers"),
        LiteClientConfig::default(),
        FailoverPolicy::default(),
    )
}

/// One frame accepted at Taira time `taira_now_ms`, retained for a resumed run.
fn save(directory: &Path, index: usize, kind: &str, bytes: &[u8], taira_now_ms: u64) {
    let path = directory.join(format!("{index:03}-{kind}.bin"));
    fs::write(&path, bytes).expect("write frame");
    fs::write(path.with_extension("ms"), taira_now_ms.to_string()).expect("write clock");
}

fn saved(directory: &Path) -> Vec<(PathBuf, u64)> {
    let mut frames: Vec<PathBuf> = fs::read_dir(directory)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .filter(|path| path.extension().is_some_and(|ext| ext == "bin"))
                .collect()
        })
        .unwrap_or_default();
    frames.sort();
    frames
        .into_iter()
        .map(|path| {
            let clock = fs::read_to_string(path.with_extension("ms"))
                .expect("frame clock")
                .trim()
                .parse()
                .expect("clock ms");
            (path, clock)
        })
        .collect()
}

fn stale_from(replay: &LightClientReplayV1) -> u64 {
    light_client::weak_subjectivity_deadline_ms_with_profiles(
        SccpChainProfilesV1::latest(),
        replay.state(),
        NETWORK,
    )
    .expect("installed")
}

fn report(replay: &LightClientReplayV1, what: &str) {
    let head = replay.light_client().expect("installed").head;
    let stale = stale_from(replay);
    println!(
        "{what}: set {} finalized {:?}, shared stale_from {stale} ms ({:.1} h from now)",
        head.latest_set_id,
        head.latest_finalized,
        (stale as f64 - now_ms() as f64) / 3_600_000.0
    );
}

/// Deploy's observation of an account: the account-state proof under the replayed light client,
/// verified as a v5r1 wallet when `wallet` holds. A refused wallet proof is kept in `directory`.
fn observe(
    directory: &Path,
    builder: &TonBuilder,
    replay: &LightClientReplayV1,
    address: [u8; 32],
    wallet: bool,
) -> Result<(), String> {
    let now = now_ms();
    let started = Instant::now();
    let proof = builder.account_state_proof(address, replay, now);
    let built = started.elapsed();
    let account = hex::encode(address);
    match (proof, wallet) {
        (Ok(proof), true) => {
            let started = Instant::now();
            match verify_wallet_state(
                &TON_TESTNET_V2,
                replay.state(),
                &proof,
                address,
                WALLET_ID,
                now,
            ) {
                Ok(verified) => {
                    println!(
                        "observe wallet: seqno {}, built {built:?}, verified {:?}",
                        verified.seqno(),
                        started.elapsed()
                    );
                    Ok(())
                }
                Err(error) => {
                    let path = directory.join(format!("observe-{}-{account}.json", now / 1_000));
                    fs::write(&path, norito::json::to_vec(&proof).expect("proof JSON"))
                        .expect("kept proof");
                    Err(format!(
                        "observe wallet {account} at {now} ms: refused: {error}; proof in {}",
                        path.display()
                    ))
                }
            }
        }
        (Ok(_), false) => {
            println!("observe inactive: a proof was built in {built:?}");
            Ok(())
        }
        (Err(BuildError::Unavailable(detail)), false) => {
            println!("observe inactive: unavailable ({detail}) in {built:?}");
            Ok(())
        }
        (Err(error), _) => Err(format!("observe {account}: not built in {built:?}: {error}")),
    }
}

/// Observe the configured accounts, logging and collecting refusals.
fn observe_all(
    directory: &Path,
    builder: &TonBuilder,
    replay: &LightClientReplayV1,
    accounts: [(Option<[u8; 32]>, bool); 2],
    refused: &mut Vec<String>,
) {
    for (address, wallet) in accounts {
        if let Some(address) = address {
            if let Err(error) = observe(directory, builder, replay, address, wallet) {
                println!("{error}");
                refused.push(error);
            }
        }
    }
}

#[test]
#[ignore = "reads public TON testnet liteservers for up to SCCP_LIVE_MAX_S seconds"]
fn ton_testnet_light_client_crosses_real_rounds() {
    let profiles = SccpChainProfilesV1::latest();
    assert_eq!(profiles.ton_for(NETWORK), Some(&TON_TESTNET_V2));
    let params = SccpLightClientParamsV1::defaults_for(NETWORK).expect("external");
    let directory = PathBuf::from(std::env::var_os("SCCP_LIVE_DIR").expect("set SCCP_LIVE_DIR"));
    fs::create_dir_all(&directory).expect("capture directory");
    let wallet = account("SCCP_LIVE_WALLET");
    let inactive = account("SCCP_LIVE_INACTIVE");
    let switches = env_u64("SCCP_LIVE_SWITCHES", 2);
    let poll = Duration::from_secs(env_u64("SCCP_LIVE_POLL_S", 60));
    let deadline = Instant::now() + Duration::from_secs(env_u64("SCCP_LIVE_MAX_S", 9_000));
    let max_bytes = SccpLightClientKeeper::default().max_advance_bytes.get();
    let builder = TonBuilder::new(TON_TESTNET_V2, lite());

    // Resume from retained frames, or bootstrap from the newest key block.
    let mut frames = saved(&directory).into_iter();
    let mut replay = if let Some((path, clock)) = frames.next() {
        let bootstrap = SccpLcBootstrapV1 {
            network: NETWORK,
            bytes: fs::read(&path).expect("bootstrap frame"),
        };
        let initial =
            light_client::verify_bootstrap_with_profiles(profiles, NETWORK, &params, &bootstrap, clock)
                .expect("the retained bootstrap verifies at its clock");
        let mut replay = LightClientReplayV1::installed(profiles, NETWORK, &initial);
        for (path, clock) in frames.by_ref() {
            let advance =
                SccpLcAdvanceBytesV1::new(fs::read(&path).expect("advance frame")).expect("bound");
            replay
                .advance(&advance, clock)
                .unwrap_or_else(|error| panic!("{} refused on replay: {error}", path.display()));
        }
        report(&replay, "resumed");
        replay
    } else {
        let started = Instant::now();
        let bootstrap = builder.bootstrap().expect("bootstrap from the newest key block");
        let built = started.elapsed();
        let now = now_ms();
        let started = Instant::now();
        let initial =
            light_client::verify_bootstrap_with_profiles(profiles, NETWORK, &params, &bootstrap, now)
                .expect("the live bootstrap verifies");
        println!(
            "bootstrap: {} bytes, built {built:?}, verified {:?}",
            bootstrap.bytes.len(),
            started.elapsed()
        );
        save(&directory, 0, "bootstrap", &bootstrap.bytes, now);
        let replay = LightClientReplayV1::installed(profiles, NETWORK, &initial);
        report(&replay, "bootstrap");
        // The shared rule decides the boundary: fresh one millisecond before, refused at it.
        let stale = stale_from(&replay);
        light_client::verify_bootstrap_with_profiles(profiles, NETWORK, &params, &bootstrap, stale - 1)
            .expect("fresh one millisecond before the stale time");
        assert!(matches!(
            light_client::verify_bootstrap_with_profiles(profiles, NETWORK, &params, &bootstrap, stale),
            Err(SccpLcError::StaleSigningSet { .. })
        ));
        assert!(
            light_client::is_aged_with_profiles(profiles, replay.state(), NETWORK, stale - 1)
                == Ok(false)
                && light_client::is_aged_with_profiles(profiles, replay.state(), NETWORK, stale)
                    == Ok(true)
        );
        replay
    };
    let accounts = [(wallet, true), (inactive, false)];
    let mut refused = Vec::new();
    observe_all(&directory, &builder, &replay, accounts, &mut refused);

    let first = replay.light_client().expect("installed").head.latest_set_id;
    let mut index = saved(&directory).len();
    let mut seen = 0;
    let mut failures = 0;
    let mut idle = 0_u64;
    while seen < switches {
        assert!(
            Instant::now() < deadline,
            "only {seen} of {switches} new key blocks after set {first} before the deadline"
        );
        thread::sleep(poll);
        let light_client = replay.light_client().expect("installed");
        let latest = light_client.head.latest_set_id;
        let budget = AdvanceBudgetV1::for_params(&light_client.params, max_bytes);
        let started = Instant::now();
        let advance = match builder.advance(latest, budget) {
            Ok(advance) => advance,
            // Nothing new yet (no key block after the stored epoch): the usual state between
            // rounds, bounded by the deadline, logged every tenth poll.
            Err(BuildError::Unavailable(detail)) => {
                failures = 0;
                idle += 1;
                if idle % 10 == 1 {
                    println!("advance from set {latest}: idle poll {idle}: {detail}");
                }
                continue;
            }
            Err(error) => {
                failures += 1;
                println!("advance from set {latest}: not built in {:?}: {error}", started.elapsed());
                assert!(failures < 30, "30 failed polls in a row");
                continue;
            }
        };
        failures = 0;
        idle = 0;
        let built = started.elapsed();
        let now = now_ms();
        let stalled = replay.clone().advance(&advance, now + STALLED_MS);
        let started = Instant::now();
        let delta = replay.advance(&advance, now).unwrap_or_else(|error| {
            panic!(
                "advance from set {latest} ({} bytes) refused at {now} ms; frames in {}: {error}",
                advance.len(),
                directory.display()
            )
        });
        let verified = started.elapsed();
        stalled.unwrap_or_else(|error| {
            panic!("advance from set {latest} refused six hours later: {error}")
        });
        save(&directory, index, "advance", advance.as_bytes(), now);
        index += 1;
        let head = replay.light_client().expect("installed").head.latest_set_id;
        println!(
            "advance from set {latest}: {} bytes, {} new sets, built {built:?}, verified {verified:?}",
            advance.len(),
            delta.new_sets.len()
        );
        if head != latest {
            seen += 1;
            report(&replay, &format!("new key block {seen}/{switches}"));
            observe_all(&directory, &builder, &replay, accounts, &mut refused);
        }
    }
    assert!(refused.is_empty(), "refused observations: {refused:#?}");
}
