//! Make the two ordinary transactions of the first two new blocks, without a private key.
//!
//! `build` makes both payloads and, for each, the 32 bytes that the account key signs. `show`
//! reads the payloads again and prints what these bytes stand for. The owner signs the two
//! message files on the machine with the key, with OpenSSL 3 or later. `finish` joins the pair
//! with the two signatures and checks the result as the importer and `taira-cut-run` do.
//!
//! This program opens no private key, no State and no network connection, and it sends nothing.
//! It takes no argument for the network: `taira_cut::transactions::draft` knows only one.
//!
//! The 32 bytes say nothing to a reader. So `show` runs on the machine with the key, directly
//! before the signature.
use std::{path::Path, process::ExitCode, time::SystemTime};

use iroha_adoption_import::taira_cut::{
    ADDRESS_PREFIX, TRANSACTION_FILES,
    transactions::{
        Position,
        draft::{Draft, Order},
    },
};
use iroha_crypto::{Algorithm, PublicKey};
use iroha_data_model::account::AccountId;

#[path = "taira-review-runtime/files.rs"]
mod files;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const USAGE: &str = "usage: taira-cut-transactions \
    build COMMIT PUBLIC_KEY ACCOUNT FEE_ASSET MOST_FEE HOURS NEW_DIR, \
    or: taira-cut-transactions show DIR PUBLIC_KEY, \
    or: taira-cut-transactions finish DIR SIGNATURE_1 SIGNATURE_2 PUBLIC_KEY NEW_DIR";
/// The exact unsigned transactions for A+1 and A+2.
const PAYLOADS: [&str; 2] = ["cut-payload-1.bin", "cut-payload-2.bin"];
/// The 32 bytes that the key signs, for A+1 and A+2.
const MESSAGES: [&str; 2] = ["cut-message-1.bin", "cut-message-2.bin"];
/// The text of `show`. No program reads it.
const TEXT: &str = "cut-transactions.txt";
/// One transaction of this kind has less than 1 KiB.
const LIMIT: usize = 64 << 10;

fn public_key(text: &str) -> Result<PublicKey> {
    match text.parse::<PublicKey>() {
        Ok(key) if key.algorithm() == Algorithm::Ed25519 && key.to_string() == text => Ok(key),
        _ => Err("PUBLIC_KEY is not ed0120 and 64 uppercase hexadecimal digits".into()),
    }
}

fn build(values: [&str; 6], folder: &Path, now_ms: u64) -> Result<Vec<String>> {
    let [commit, key, account, asset, most, hours] = values;
    let key = public_key(key)?;
    let own = AccountId::new(key.clone()).to_i105_for_discriminant(ADDRESS_PREFIX)?;
    if account != own {
        return Err("ACCOUNT is not the new address of PUBLIC_KEY on this network".into());
    }
    let order = Order {
        commit: commit.to_owned(),
        key,
        asset: asset
            .parse()
            .map_err(|error| format!("FEE_ASSET is no asset definition: {error}"))?,
        most: most
            .parse()
            .map_err(|error| format!("MOST_FEE is no amount: {error}"))?,
        hours: hours
            .parse()
            .map_err(|error| format!("HOURS is no number: {error}"))?,
    };
    let key = order.key.clone();
    let draft = Draft::new(order, now_ms)?;
    let lines = draft.lines()?;
    let (payloads, messages) = (draft.payloads(), draft.messages());
    let text = lines.join("\n") + "\n";
    files::publish(
        folder,
        &[
            (PAYLOADS[0], &payloads[0]),
            (PAYLOADS[1], &payloads[1]),
            (MESSAGES[0], &messages[0]),
            (MESSAGES[1], &messages[1]),
            (TEXT, text.as_bytes()),
        ],
    )?;
    // What the files say now, not what was meant.
    Ok(open(folder, key)?.lines()?)
}

/// Read the pair back and check every byte of it.
fn open(folder: &Path, key: PublicKey) -> Result<Draft> {
    let read = |name: &str| files::read(&folder.join(name), LIMIT);
    let payloads = [read(PAYLOADS[0])?, read(PAYLOADS[1])?];
    let messages = [read(MESSAGES[0])?, read(MESSAGES[1])?];
    Ok(Draft::read(
        [&payloads[0], &payloads[1]],
        [&messages[0], &messages[1]],
        key,
    )?)
}

fn finish(draft: Draft, signatures: [&str; 2], folder: &Path) -> Result<Vec<String>> {
    let [first, second] = signatures.map(|path| files::read(Path::new(path), LIMIT));
    let (wires, [one, two]) = draft.join([&first?, &second?])?;
    files::publish(
        folder,
        &[
            (TRANSACTION_FILES[0], &wires[0]),
            (TRANSACTION_FILES[1], &wires[1]),
        ],
    )?;
    let mut lines = one.lines(Position::First);
    lines.extend(two.lines(Position::Second));
    Ok(lines)
}

/// Run one step. Returns the lines for the owner.
fn run(args: &[&str], now_ms: u64) -> Result<Vec<String>> {
    match *args {
        ["build", commit, key, account, asset, most, hours, folder] => build(
            [commit, key, account, asset, most, hours],
            Path::new(folder),
            now_ms,
        ),
        ["show", folder, key] => Ok(open(Path::new(folder), public_key(key)?)?.lines()?),
        ["finish", folder, first, second, key, target] => finish(
            open(Path::new(folder), public_key(key)?)?,
            [first, second],
            Path::new(target),
        ),
        _ => Err(USAGE.into()),
    }
}

/// Unix time of this machine in milliseconds. `show` prints it, so that the owner can compare
/// it with another clock.
fn now_ms() -> Result<u64> {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
    Ok(u64::try_from(now.as_millis())?)
}

fn main() -> ExitCode {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let args = args.iter().map(String::as_str).collect::<Vec<_>>();
    match now_ms().and_then(|now| run(&args, now)) {
        Ok(lines) => {
            for line in lines {
                println!("{line}");
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("taira-cut-transactions: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
#[path = "taira-cut-transactions/tests.rs"]
mod tests;
