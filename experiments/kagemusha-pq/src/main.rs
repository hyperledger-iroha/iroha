//! Local proof runner. All keys are generated in RAM. Only public records leave the process.
use anyhow::{Context, Result, bail, ensure};
use kagemusha_pq_recursive::{
    Engine, Identity, Key, Settlement, Wallet,
    grant::{self, AuthoritySet, Grant},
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

struct Leg {
    request: Vec<u8>,
    payment: Vec<u8>,
    credit: Vec<u8>,
}

fn transfer(
    a: &mut Wallet<'_>,
    b: &mut Wallet<'_>,
    payer: u32,
    payee: u32,
    amount: u128,
    fee: u128,
) -> Result<Leg> {
    let request = timed("request", || b.request(payer, amount, fee))?;
    let before = (a.balance(), b.balance());
    let payment = timed("send", || a.send(&request, payee, amount, fee))?;
    let credit = timed("receive", || b.receive(&payment))?;
    timed("acknowledge", || a.acknowledge(&credit))?;
    println!(
        "request_bytes={} payment_bytes={} credit_bytes={}",
        request.len(),
        payment.len(),
        credit.len()
    );
    ensure!(
        a.balance()
            .checked_add(amount)
            .and_then(|x| x.checked_add(fee))
            == Some(before.0)
    );
    ensure!(b.balance().checked_sub(amount) == Some(before.1));
    Ok(Leg {
        request,
        payment,
        credit,
    })
}

fn run(engine: &Engine, dir: Option<&Path>) -> Result<()> {
    let keys = [
        Key::generate()?,
        Key::generate()?,
        Key::generate()?,
        Key::generate()?,
    ];
    let public = keys.each_ref().map(Key::public_key);
    let pins = AuthoritySet::new(public)?;
    let [alice, bob, c, d] = [
        Identity::generate()?,
        Identity::generate()?,
        Identity::generate()?,
        Identity::generate()?,
    ];
    let entries = [alice.entry(100), bob.entry(0), c.entry(0), d.entry(0)];
    let bytes = timed("issue", || {
        grant::issue(
            &pins,
            scope(),
            engine.key_id(),
            &entries,
            [(0, &keys[0]), (1, &keys[1]), (3, &keys[3])],
        )
    })?;
    drop(keys);
    let grant = timed("verify_grant", || {
        Grant::verify(&pins, scope(), engine.key_id(), 100, &bytes)
    })?;
    let mut a = timed("bootstrap_0", || {
        Wallet::bootstrap(engine, &grant, 0, alice)
    })?;
    let mut b = timed("bootstrap_1", || Wallet::bootstrap(engine, &grant, 1, bob))?;
    timed("load", || a.load())?;
    ensure!((a.balance(), b.balance()) == (100, 0));
    let first = timed("leg_1", || transfer(&mut a, &mut b, 0, 1, 10, 0))?;
    ensure!((a.balance(), b.balance()) == (90, 10));
    let second = timed("leg_2", || transfer(&mut b, &mut a, 1, 0, 4, 1))?;
    ensure!((a.balance(), b.balance()) == (94, 5));
    let exit0 = timed("redeem_0", || a.redeem())?;
    let exit1 = timed("redeem_1", || b.redeem())?;
    ensure!((a.balance(), b.balance()) == (0, 0));
    reconcile(engine, &grant, &exit0, &exit1)?;
    if let Some(dir) = dir {
        fs::create_dir(dir)?;
        for (name, data) in [
            ("pins", public.as_flattened()),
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
            File::create_new(dir.join(format!("{name}.bin")))?.write_all(data)?;
        }
    }
    Ok(())
}

fn reconcile<'a>(
    engine: &'a Engine,
    g: &'a Grant,
    exit0: &[u8],
    exit1: &[u8],
) -> Result<Settlement<'a>> {
    let mut book = Settlement::new(engine, g)?;
    ensure!(timed("settle_0", || book.settle(exit0))? == (0, 94));
    ensure!(timed("settle_1", || book.settle(exit1))? == (1, 5));
    ensure!(book.remaining() == 1 && book.settle(exit0).is_err() && book.settle(exit1).is_err());
    println!("reserve=100 payout_0=94 payout_1=5 fee_retained=1 replay_rejected=true");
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
fn audit(engine: &Engine, dir: &Path) -> Result<()> {
    let bytes = read(dir, "pins")?;
    let (public, rest) = bytes.as_chunks::<1952>();
    ensure!(rest.is_empty());
    let pins = AuthoritySet::new(public.try_into()?)?;
    let grant = Grant::verify(&pins, scope(), engine.key_id(), 100, &read(dir, "grant")?)?;
    let book = reconcile(engine, &grant, &read(dir, "exit0")?, &read(dir, "exit1")?)?;
    for (index, expected) in [(1, (0, 1, 10, 0)), (2, (1, 0, 4, 1))] {
        let request = read(dir, &format!("request{index}"))?;
        let payment = read(dir, &format!("payment{index}"))?;
        let credit = read(dir, &format!("credit{index}"))?;
        ensure!(
            book.covered_transfer(&request, &payment, &credit)? == expected,
            "wrong terms"
        );
        println!("verified_leg={index}");
    }
    Ok(())
}

fn execute() -> Result<()> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let (engine, counts) = timed("compile", Engine::compile_with_stats)?;
    let pin = engine.key_id().map(|x| format!("{x:02x}")).concat();
    println!(
        "pin={pin} rows={} proof_bytes={} workers={} gates={counts:?}",
        engine.rows(),
        engine.proof_bytes(),
        rayon::current_num_threads()
    );
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["pin"] => Ok(()),
        ["run", expected, rounds, path] => {
            ensure!(*expected == pin, "unexpected circuit");
            let n = rounds.parse::<usize>()?;
            ensure!((1..=10).contains(&n));
            let dir = Path::new(path);
            ensure!(!dir.try_exists()?, "output already exists");
            for i in 1..=n {
                println!("round={i}");
                timed("round", || run(&engine, (i == 1).then_some(dir)))?;
            }
            Ok(())
        }
        ["verify", expected, path] => {
            ensure!(*expected == pin, "unexpected circuit");
            timed("verify_public", || audit(&engine, Path::new(path)))
        }
        [] => timed("round", || run(&engine, None)),
        _ => bail!("expected pin, run PIN ROUNDS NEW_DIR, verify PIN DIR, or no arguments"),
    }
}

fn main() -> Result<()> {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(execute)?
        .join()
        .map_err(|_| anyhow::anyhow!("worker failed"))?
}
