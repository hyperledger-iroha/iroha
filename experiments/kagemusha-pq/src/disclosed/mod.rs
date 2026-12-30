//! Disclosed, bounded recursive history openings. Only ephemeral self-issued
//! allocations are used here. The handset exports public records, never keys
//! for signing or secrets for unspent events.

mod frame;
mod grant;
mod ots;
mod proof;
#[cfg(test)]
mod tests;
mod wallet;

use crate::auth::Key;
use anyhow::{Context, Result, anyhow, bail, ensure};
use grant::Grant;
use proof::Terms;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    time::Instant,
};
use wallet::{Book, Owner, Transfer, Wallet, verify_transfer};

fn report(stage: &str, start: Instant) -> Result<()> {
    let us = start.elapsed().as_micros();
    let peak = fs::read_to_string("/proc/self/status").ok().and_then(|s| {
        s.lines().find_map(|line| {
            line.strip_prefix("VmHWM:")?
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()
        })
    });
    println!(
        "stage={stage} wall_us={us} vm_hwm_kib={}",
        peak.map_or_else(|| "na".to_owned(), |n| n.to_string())
    );
    std::io::stdout().flush()?;
    Ok(())
}

struct Allocation {
    owners: [Owner; 4],
    pins: [[u8; 1952]; 4],
    scope: [u8; 32],
    bytes: Vec<u8>,
    grant: Grant,
}

fn allocate(balances: [u128; 4]) -> Result<Allocation> {
    let issuers = [
        Key::generate()?,
        Key::generate()?,
        Key::generate()?,
        Key::generate()?,
    ];
    let pins = issuers.each_ref().map(Key::public_key);
    let owners = [
        Owner::generate()?,
        Owner::generate()?,
        Owner::generate()?,
        Owner::generate()?,
    ];
    let mut scope = [0; 32];
    getrandom::fill(&mut scope).map_err(|_| anyhow!("scope entropy unavailable"))?;
    let roster = std::array::from_fn(|i| owners[i].proposal(balances[i]));
    let bytes = grant::issue(
        &issuers,
        scope,
        roster,
        owners.each_ref().map(|owner| &owner.key),
    )?;
    drop(issuers);
    let reserve = balances
        .into_iter()
        .try_fold(0u128, u128::checked_add)
        .context("allocation overflow")?;
    let grant = Grant::verify(&pins, scope, reserve, &bytes)?;
    Ok(Allocation {
        owners,
        pins,
        scope,
        bytes,
        grant,
    })
}

fn exchange(
    payer: &mut Wallet<'_>,
    recipient: &mut Wallet<'_>,
    terms: Terms,
    stage: &str,
) -> Result<Transfer> {
    let before = (payer.balance(), recipient.balance());
    let started = Instant::now();
    let request = recipient.request(terms)?;
    let issued = Instant::now();
    let payment = payer.send(&request, terms)?;
    let sent = Instant::now();
    let credit = recipient.receive(&payment)?;
    let received = Instant::now();
    payer.acknowledge(&credit)?;
    let acknowledged = Instant::now();
    report(stage, started)?;
    println!(
        "exchange={stage} request_us={} send_us={} receive_us={} acknowledge_us={} request_bytes={} payment_bytes={} credit_bytes={}",
        (issued - started).as_micros(),
        (sent - issued).as_micros(),
        (received - sent).as_micros(),
        (acknowledged - received).as_micros(),
        request.len(),
        payment.len(),
        credit.len()
    );
    ensure!(
        before
            .0
            .checked_sub(terms.amount)
            .and_then(|n| n.checked_sub(terms.fee))
            == Some(payer.balance()),
        "unexpected payer balance"
    );
    ensure!(
        before.1.checked_add(terms.amount) == Some(recipient.balance()),
        "unexpected payee balance"
    );
    Ok(Transfer {
        request,
        payment,
        credit,
    })
}

const FIRST: Terms = Terms {
    from: 0,
    to: 1,
    amount: 10,
    fee: 0,
};
const SECOND: Terms = Terms {
    from: 1,
    to: 0,
    amount: 4,
    fee: 1,
};

fn reconcile(grant: &Grant, a: &[u8], b: &[u8], legs: [&Transfer; 2]) -> Result<()> {
    let mut book = Book::new(grant);
    ensure!(book.settle(a)? == (0, 94) && book.settle(b)? == (1, 5));
    ensure!(book.settle(a).is_err() && book.settle(b).is_err() && book.remaining == 1);
    ensure!(book.cover(legs[0])? == FIRST && book.cover(legs[1])? == SECOND);
    println!("reserve=100 payout_0=94 payout_1=5 fee_retained=1 replay_rejected=true");
    Ok(())
}

fn run(path: &Path) -> Result<()> {
    ensure!(!path.try_exists()?, "expected fresh directory");
    let started = Instant::now();
    let Allocation {
        owners: [alice, bob, _, _],
        pins,
        scope,
        bytes,
        grant,
    } = allocate([100, 0, 0, 0])?;
    let mut a = Wallet::bootstrap(&grant, 0, alice)?;
    let mut b = Wallet::bootstrap(&grant, 1, bob)?;
    a.load()?;
    ensure!((a.balance(), b.balance()) == (100, 0));
    report("prepare", started)?;
    let first = exchange(&mut a, &mut b, FIRST, "leg_1")?;
    report("through_first_ack", started)?;
    ensure!((a.balance(), b.balance()) == (90, 10));
    let second = exchange(&mut b, &mut a, SECOND, "leg_2")?;
    ensure!((a.balance(), b.balance()) == (94, 5));
    let exit0 = a.redeem()?;
    let exit1 = b.redeem()?;
    ensure!((a.balance(), b.balance()) == (0, 0));
    drop((a, b));
    reconcile(&grant, &exit0, &exit1, [&first, &second])?;
    report("all_money", started)?;
    fs::create_dir(path)?;
    for (name, record) in [
        ("pins", pins.as_flattened()),
        ("scope", &scope),
        ("grant", &bytes),
        ("request1", &first.request),
        ("payment1", &first.payment),
        ("credit1", &first.credit),
        ("request2", &second.request),
        ("payment2", &second.payment),
        ("credit2", &second.credit),
        ("exit0", &exit0),
        ("exit1", &exit1),
    ] {
        File::create_new(path.join(format!("{name}.bin")))?.write_all(record)?;
    }
    println!("run_ok=true");
    Ok(())
}

fn read(path: &Path, name: &str, cap: usize) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    File::open(path.join(format!("{name}.bin")))?
        .take(cap as u64 + 1)
        .read_to_end(&mut buf)?;
    ensure!(
        !buf.is_empty() && buf.len() <= cap,
        "invalid public record length"
    );
    Ok(buf)
}

fn sha(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn verify(path: &Path, pins_hash: &str, scope_hash: &str, grant_hash: &str) -> Result<()> {
    let start = Instant::now();
    let pins = read(path, "pins", 7808)?;
    let scope = read(path, "scope", 32)?;
    let bytes = read(path, "grant", 36 * 1024)?;
    ensure!(
        pins.len() == 7808
            && sha(&pins) == pins_hash
            && sha(&scope) == scope_hash
            && sha(&bytes) == grant_hash,
        "unapproved fixture"
    );
    let grant = Grant::verify(
        pins.as_chunks::<1952>().0.try_into()?,
        scope.as_slice().try_into()?,
        100,
        &bytes,
    )?;
    let fetch = |n: &str| read(path, n, frame::MAX);
    let mut legs = Vec::new();
    for (i, expected) in [(1, FIRST), (2, SECOND)] {
        let request = fetch(&format!("request{i}"))?;
        let payment = fetch(&format!("payment{i}"))?;
        let credit = fetch(&format!("credit{i}"))?;
        ensure!(verify_transfer(&grant, &request, &payment, &credit)? == expected);
        legs.push(Transfer {
            request,
            payment,
            credit,
        });
        println!("verified_leg={i}");
    }
    reconcile(
        &grant,
        &fetch("exit0")?,
        &fetch("exit1")?,
        [&legs[0], &legs[1]],
    )?;
    report("verify_public", start)?;
    println!("verify_ok=true");
    Ok(())
}

// Use the maximum reserve and cross three 32-bit limb boundaries.
// With per-event approvals each independent pair fills its receipt
// budget. With prefix endorsements a single cycle fills all 32 slots.
fn stress() -> Result<()> {
    let start = Instant::now();
    let amounts = if crate::EVENT_APPROVALS {
        [u128::MAX - (1u128 << 100) - 200, 100, 1u128 << 100, 100]
    } else {
        [u128::MAX - 300, 100, 100, 100]
    };
    let Allocation { owners, grant, .. } = allocate(amounts)?;
    let mut accounts = Vec::new();
    for (i, owner) in owners.into_iter().enumerate() {
        let mut w = Wallet::bootstrap(&grant, i as u8, owner)?;
        w.load()?;
        accounts.push(w);
    }
    let mut expected = amounts;
    let mut peak = 0;
    let mut payment_peak = 0;
    let mut transfers = Vec::new();
    let mut exit_peak = 0;
    let links: &[(usize, usize)] = if crate::EVENT_APPROVALS {
        &[(0, 1), (1, 0), (2, 3), (3, 2)]
    } else {
        &[
            (0, 1),
            (1, 2),
            (2, 3),
            (3, 0),
            (0, 1),
            (1, 2),
            (2, 3),
            (3, 0),
            (0, 1),
            (2, 3),
        ]
    };
    for (index, &(a, b)) in links.iter().enumerate() {
        let amount = if index < 4 {
            (1u128 << 96) + 7 - 2 * (index as u128)
        } else {
            5
        };
        let terms = Terms {
            from: a as u8,
            to: b as u8,
            amount,
            fee: 1,
        };
        let [payer, payee] = accounts.get_disjoint_mut([a, b])?;
        let t = exchange(payer, payee, terms, &format!("stress_{}", index + 1))?;
        ensure!(verify_transfer(&grant, &t.request, &t.payment, &t.credit)? == terms);
        expected[a] = expected[a]
            .checked_sub(amount + 1)
            .context("debit underflow")?;
        expected[b] = expected[b].checked_add(amount).context("credit overflow")?;
        ensure!(payer.balance() == expected[a] && payee.balance() == expected[b]);
        payment_peak = payment_peak.max(t.payment.len());
        peak = peak
            .max(t.credit.len())
            .max(t.payment.len())
            .max(t.request.len());
        transfers.push((terms, t));
    }
    let mut book = Book::new(&grant);
    for (i, w) in accounts.iter_mut().enumerate().rev() {
        let exit = w.redeem()?;
        peak = peak.max(exit.len());
        exit_peak = exit_peak.max(exit.len());
        ensure!(book.settle(&exit)? == (i as u8, expected[i]) && w.balance() == 0);
        ensure!(book.settle(&exit).is_err() && w.redeem()? == exit);
    }
    for (terms, t) in transfers {
        ensure!(book.cover(&t)? == terms);
    }
    ensure!(book.remaining == links.len() as u128 && peak <= frame::MAX);
    let count = links.len();
    let events = 12 + count * 2;
    println!(
        "wallets=4 events={events} transfers={count} reserve={} retained={} payment_peak_bytes={payment_peak} frame_peak_bytes={peak} exit_peak_bytes={exit_peak}",
        u128::MAX,
        book.remaining
    );
    report("stress", start)?;
    println!("stress_ok=true");
    Ok(())
}

// Exercise settlement after a permanent refusal and after spending exactly
// the remaining balance. This runs separately from the timed exchanges.
fn limits() -> Result<()> {
    ensure!(crate::EVENT_APPROVALS, "per-event approvals required");
    let Allocation {
        owners: [a, b, c, d],
        grant,
        ..
    } = allocate([100, 0, 10, 0])?;
    let mut a = Wallet::bootstrap(&grant, 0, a)?;
    let mut b = Wallet::bootstrap(&grant, 1, b)?;
    let mut c = Wallet::bootstrap(&grant, 2, c)?;
    let mut d = Wallet::bootstrap(&grant, 3, d)?;
    a.load()?;
    c.load()?;
    let request = b.request(FIRST)?;
    ensure!(a.refusal(&request).is_err());
    let first = exchange(&mut a, &mut b, FIRST, "limit_1")?;
    let second = exchange(&mut b, &mut a, SECOND, "limit_2")?;
    ensure!(a.refusal(&request).is_err());
    let terms = Terms {
        from: 0,
        to: 2,
        amount: 2,
        fee: 0,
    };
    let request = c.request(terms)?;
    ensure!(a.send(&request, terms).is_err() && a.balance() == 94);
    ensure!(c.redeem().is_err() && c.balance() == 10);
    let decline = a.refusal(&request)?;
    ensure!(a.refusal(&request)? == decline);
    let mut corrupt = decline.clone();
    corrupt[0] ^= 1;
    ensure!(c.release_request(&corrupt).is_err() && c.request(terms)? == request);
    c.release_request(&decline)?;
    ensure!(c.release_request(&decline).is_err() && c.balance() == 10);
    let renewed = c.request(terms)?;
    ensure!(request != renewed && c.release_request(&decline).is_err());
    c.release_request(&a.refusal(&renewed)?)?;
    let all = Terms {
        from: 2,
        to: 3,
        amount: 10,
        fee: 0,
    };
    let third = exchange(&mut c, &mut d, all, "limit_3")?;
    let mut book = Book::new(&grant);
    let close = c.redeem()?;
    ensure!(book.settle(&close)? == (2, 0) && book.settle(&close).is_err());
    ensure!(book.settle(&d.redeem()?)? == (3, 10));
    ensure!(book.settle(&a.redeem()?)? == (0, 94));
    ensure!(book.settle(&b.redeem()?)? == (1, 5));
    ensure!(book.cover(&first)? == FIRST && book.cover(&second)? == SECOND);
    ensure!(book.cover(&third)? == all && book.remaining == 1);
    println!(
        "refusal_bytes={} zero_exit_bytes={} payouts=94,5,0,10 retained=1 covered=3",
        decline.len(),
        close.len()
    );
    println!("limits_ok=true");
    Ok(())
}

pub(super) fn execute(args: &[String]) -> Result<()> {
    let profile = if crate::EVENT_APPROVALS {
        "event_approvals_v1"
    } else {
        "disclosed_v1"
    };
    println!(
        "profile={profile} workers={} private_proof=false",
        rayon::current_num_threads()
    );
    match args {
        [op, path] if op == "run" => run(Path::new(path)),
        [op, path, pins, scope, grant] if op == "verify" => {
            verify(Path::new(path), pins, scope, grant)
        }
        [op] if op == "stress" => stress(),
        [op] if op == "limits" && crate::EVENT_APPROVALS => limits(),
        _ => bail!(
            "expected run NEW_DIR, verify DIR PINS_SHA256 SCOPE_SHA256 GRANT_SHA256 or stress"
        ),
    }
}

#[cfg(test)]
mod command_tests {
    use super::*;

    #[test]
    fn public_files_replay_only_under_correct_anchors_and_records() -> Result<()> {
        let mut tag = [0u8; 16];
        getrandom::fill(&mut tag).map_err(|_| anyhow!("temporary name entropy"))?;
        let directory = std::env::temp_dir().join(format!("disclosed-{}", sha(&tag)));
        fs::create_dir(&directory)?;
        let run_dir = directory.join("out");
        let path = run_dir.to_str().context("temporary path")?.to_owned();
        let issue = [String::from("run"), path.clone()];
        execute(&issue)?;
        ensure!(execute(&issue).is_err());
        let pin = |name| -> Result<String> { Ok(sha(&read(&run_dir, name, 36 * 1024)?)) };
        let args = [
            String::from("verify"),
            path,
            pin("pins")?,
            pin("scope")?,
            pin("grant")?,
        ];
        execute(&args)?;
        for index in 2..5 {
            let mut bad = args.clone();
            bad[index] = "00".repeat(32);
            ensure!(execute(&bad).is_err());
        }
        let target = run_dir.join("credit1.bin");
        let mut bytes = fs::read(&target)?;
        bytes[0] ^= 1;
        fs::write(&target, bytes)?;
        ensure!(execute(&args).is_err());
        ensure!(execute(&[]).is_err());
        fs::remove_dir_all(directory)?;
        Ok(())
    }

    #[test]
    fn only_per_event_profile_accepts_capacity_refusals() -> Result<()> {
        let result = execute(&[String::from("limits")]);
        if crate::EVENT_APPROVALS {
            result?;
        } else {
            ensure!(result.is_err());
        }
        Ok(())
    }

    #[test]
    fn four_wallets_at_event_limit_and_maximum_reserve() -> Result<()> {
        execute(&[String::from("stress")])
    }
}
