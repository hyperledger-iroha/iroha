//! Local offline verification of the linearized two-parent profile.
use anyhow::{Context, Result, bail, ensure};
use kagemusha_pq_recursive::{
    Engine, Settlement, Verifier,
    grant::{AuthoritySet, Grant},
};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    time::Instant,
};

fn scope() -> [u8; 32] {
    Sha256::digest(b"isolated-recursive-wallet/local/test-unit/epoch-1").into()
}

fn timed<T>(stage: &str, f: impl FnOnce() -> Result<T>) -> Result<T> {
    let started = Instant::now();
    let result = f().with_context(|| format!("stage {stage}"))?;
    let wall_us = started.elapsed().as_micros();
    let hwm = fs::read_to_string("/proc/self/status").ok().and_then(|s| {
        s.lines().find_map(|l| {
            l.strip_prefix("VmHWM:")?
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()
        })
    });
    println!(
        "stage={stage} wall_us={wall_us} vm_hwm_kib={}",
        hwm.map_or("na".to_owned(), |x| x.to_string())
    );
    std::io::stdout().flush()?;
    Ok(result)
}

fn reconcile<'a>(
    engine: &'a Verifier,
    g: &'a Grant,
    exit0: &[u8],
    exit1: &[u8],
) -> Result<Settlement<'a>> {
    let mut book = Settlement::new(engine, g)?;
    ensure!(timed("settle_0", || book.settle(exit0))? == (0, 91));
    ensure!(timed("settle_1", || book.settle(exit1))? == (1, 8));
    ensure!(book.remaining() == 1 && book.settle(exit0).is_err() && book.settle(exit1).is_err());
    ensure!(book.remaining() == 1);
    println!("reserve=100 payout_0=91 payout_1=8 fee_retained=1 replay_rejected=true");
    Ok(book)
}

fn read(dir: &Path, name: &str) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    File::open(dir.join(format!("{name}.bin")))?
        .take((2 << 20) + 1)
        .read_to_end(&mut buf)?;
    ensure!(!buf.is_empty() && buf.len() <= 2 << 20, "record length");
    Ok(buf)
}

// Recheck the exported test session, whose public roster is supplied by the test.
// An application must get its trust anchors independently.
fn audit(engine: &Verifier, dir: &Path) -> Result<()> {
    let bytes = read(dir, "pins")?;
    let (public, rest) = bytes.as_chunks::<1952>();
    ensure!(rest.is_empty());
    let pins = AuthoritySet::new(public.try_into()?)?;
    let grant = Grant::verify(&pins, scope(), engine.key_id(), 100, &read(dir, "grant")?)?;
    let book = reconcile(engine, &grant, &read(dir, "exit0")?, &read(dir, "exit1")?)?;
    for (index, expected) in [(1, (0, 1, 10, 0)), (2, (1, 0, 4, 1)), (3, (0, 1, 3, 0))] {
        let request = read(dir, &format!("request{index}"))?;
        let payment = read(dir, &format!("payment{index}"))?;
        let credit = read(dir, &format!("credit{index}"))?;
        ensure!(
            book.covered_transfer(&request, &payment, &credit)? == expected,
            "wrong terms"
        );
        println!(
            "verified_leg={index} request_bytes={} payment_bytes={} credit_bytes={}",
            request.len(),
            payment.len(),
            credit.len()
        );
    }
    Ok(())
}

fn parse_hex<const N: usize>(value: &str) -> Result<[u8; N]> {
    ensure!(
        value.len() == 2 * N
            && value
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')),
        "expected lowercase hexadecimal pin"
    );
    let mut out = [0; N];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&value[2 * i..2 * i + 2], 16)?;
    }
    Ok(out)
}

fn report(engine: &Verifier, counts: &[usize]) {
    let pin = engine.key_id().map(|x| format!("{x:02x}")).concat();
    println!(
        "pin={pin} rows={} proof_limit_bytes={} workers={} gates={counts:?}",
        engine.rows(),
        engine.proof_bytes(),
        rayon::current_num_threads()
    );
}

fn execute() -> Result<()> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let arguments = args.iter().map(String::as_str).collect::<Vec<_>>();
    // The pin is supplied independently of the test roster. Rebuild the
    // complete local verifier in every process. No peer-selected setup.
    match arguments.as_slice() {
        ["pin"] => {}
        ["verify", pin, _] => {
            parse_hex::<32>(pin)?;
        }
        _ => bail!("expected pin or verify PIN DIR"),
    }
    let (engine, counts) = timed("compile", Engine::compile_with_stats)?;
    report(&engine, &counts);
    if let Some(expected) = arguments.get(1) {
        ensure!(
            parse_hex::<32>(expected)? == engine.key_id(),
            "unexpected circuit"
        );
    }
    match arguments.as_slice() {
        ["pin"] => Ok(()),
        ["verify", _, path] => timed("verify_public", || audit(&engine, Path::new(path))),
        _ => bail!("unexpected arguments"),
    }
}

fn main() -> Result<()> {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(execute)?
        .join()
        .map_err(|_| anyhow::anyhow!("worker failed"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installation_pins_are_full_length_and_canonical() {
        assert_eq!(parse_hex::<2>("01af").unwrap(), [1, 175]);
        for invalid in ["1af", "0001af", "01Ag", "01AF", " 1af", "00é"] {
            assert!(parse_hex::<2>(invalid).is_err());
        }
    }
}
