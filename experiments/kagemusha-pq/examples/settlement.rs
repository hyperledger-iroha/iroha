//! Offline reconciliation with an independently approved public setup,
//! issuer roster, grant, scope and reserve. No wallet keys or ledger access.
//! The caller must keep the latest committed checkpoint independently.

use std::{env, fs::File, io::Read};

use anyhow::{Result, bail, ensure};
use kagemusha_pq_recursive::{
    MAX_SETUP, Verifier,
    grant::{AuthoritySet, Grant, MAX_GRANT, PublicKey},
    journal::Journal,
};
use sha2::{Digest as _, Sha384};

const ROSTER_BYTES: usize = 4 * size_of::<PublicKey>();

fn pin<const N: usize>(s: &str) -> Result<[u8; N]> {
    ensure!(
        s.len() == 2 * N
            && s.bytes()
                .all(|x| x.is_ascii_digit() || matches!(x, b'a'..=b'f')),
        "invalid pin"
    );
    let mut out = [0; N];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16)?;
    }
    Ok(out)
}

fn read(path: &str, bound: usize) -> Result<Vec<u8>> {
    let file = File::open(path)?;
    ensure!(file.metadata()?.is_file(), "expected a regular file");
    let mut data = Vec::new();
    file.take(bound as u64 + 1).read_to_end(&mut data)?;
    ensure!((1..=bound).contains(&data.len()), "file outside bounds");
    Ok(data)
}

fn authenticated(bytes: &[u8], expected: &str) -> Result<()> {
    ensure!(
        Sha384::digest(bytes).as_slice() == pin::<48>(expected)?,
        "unapproved input"
    );
    Ok(())
}

fn execute(args: &[&str]) -> Result<()> {
    let [
        circuit,
        setup,
        setup_sha,
        roster,
        roster_sha,
        scope,
        amount,
        grant,
        grant_sha,
        dir,
        operation @ ..,
    ] = args
    else {
        bail!(
            "expected CIRCUIT SETUP SETUP_SHA384 ROSTER ROSTER_SHA384 SCOPE RESERVE GRANT GRANT_SHA384 BOOK OPERATION"
        );
    };
    let reserve = amount.parse::<u128>()?;
    ensure!(
        reserve != 0 && reserve.to_string() == *amount,
        "invalid reserve"
    );
    let issuer_bytes = read(roster, ROSTER_BYTES)?;
    authenticated(&issuer_bytes, roster_sha)?;
    let keys: &[u8; ROSTER_BYTES] = issuer_bytes.as_slice().try_into()?;
    let slots: &[PublicKey; 4] = keys.as_chunks::<1952>().0.try_into()?;
    let authorities = AuthoritySet::new(*slots)?;
    let allocation = read(grant, MAX_GRANT)?;
    authenticated(&allocation, grant_sha)?;
    let key = pin(circuit)?;
    let grant = Grant::verify(&authorities, pin(scope)?, key, reserve, &allocation)?;
    let verifier = Verifier::from_approved(&read(setup, MAX_SETUP)?, pin(setup_sha)?, key)?;
    let book = match operation {
        ["init"] => Journal::create(dir, &verifier, &grant)?,
        ["record", checkpoint, note] => {
            let data = read(note, 2 << 20)?;
            let mut book = Journal::open_at(dir, &verifier, &grant, pin(checkpoint)?)?;
            let (slot, value) = book.settle(&data)?;
            println!("recorded_slot={slot} amount={value}");
            book
        }
        ["check", checkpoint] => Journal::open_at(dir, &verifier, &grant, pin(checkpoint)?)?,
        ["cover", checkpoint, request, payment, credit] => {
            let expected = pin(checkpoint)?;
            let mut book = Journal::open_at(dir, &verifier, &grant, expected)?;
            let (payer, recipient, amount, fee) = book.covered_transfer(
                expected,
                &read(request, 2 << 20)?,
                &read(payment, 2 << 20)?,
                &read(credit, 2 << 20)?,
            )?;
            println!("covered=true payer={payer} recipient={recipient} amount={amount} fee={fee}");
            book
        }
        ["receipt", note] => {
            // Lost-response inspection only. This never records a redemption
            // or treats the observed checkpoint as independently approved.
            let book = Journal::open(dir, &verifier, &grant)?;
            match book.receipt(&read(note, 2 << 20)?)? {
                Some((slot, value)) => println!("prior_receipt=true slot={slot} amount={value}"),
                None => println!("prior_receipt=false"),
            }
            book
        }
        _ => bail!(
            "expected init, check CHECKPOINT, record CHECKPOINT NOTE, cover CHECKPOINT REQUEST PAYMENT CREDIT or receipt NOTE"
        ),
    };
    let hash = book.checkpoint()?.map(|x| format!("{x:02x}")).concat();
    println!(
        "checkpoint={hash} remaining={} external_payout=false",
        book.remaining()?
    );
    Ok(())
}

fn main() -> Result<()> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    execute(&args.iter().map(String::as_str).collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn required_anchors_are_exact() -> Result<()> {
        assert!(execute(&[]).is_err());
        assert_eq!(pin::<2>("ab01")?, [0xab, 1]);
        for invalid in ["aB01", "ab0", "ab010", "é01"] {
            assert!(pin::<2>(invalid).is_err());
        }
        let bytes = read(file!(), 128 * 1024)?;
        let hash: [u8; 48] = Sha384::digest(&bytes).into();
        let digest = hash.map(|v| format!("{v:02x}")).concat();
        authenticated(&bytes, &digest)?;
        assert!(authenticated(&bytes[1..], &digest).is_err());
        assert!(read(file!(), 1).is_err());
        Ok(())
    }
}
