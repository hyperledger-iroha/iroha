//! Direct Goldilocks column commitment and a masked linear equation.
//! This deliberately oversized experiment exercises the entire tensor.
//! TODO: supply extraction for arbitrary commitments, a reviewed parameter
//! set, joint hiding and a recursive authentication argument before use.
use super::*;
use crate::column_packet::{self as packet, Statement};
use plonky2::field::types::Field64;
use std::sync::OnceLock;

// Each column is 1024 canonical base words, then independent random bytes.
const SIDE: usize = 1024;
const DATA: usize = 8 * SIDE;
const BLIND: usize = 1152;
const WIDTH: usize = DATA + BLIND;
const ROWS: usize = 128;
const LANES: usize = 16;
const J: i64 = (SIDE * 255 * 255) as i64;
const BOUND: i64 = 1 << 47;
const _: () = assert!(
    SIDE * SIDE == 1 << 20
        && WIDTH == 9344
        && packet::IMAGE == SIDE * ROWS * 8
        && packet::RESPONSE == LANES * WIDTH * 6
        && WIDTH < 1 << 14
        && BOUND + J < 1 << 48
);
const Q: u64 = F::ORDER;
type Word = [u64; 2];
fn raw(x: E) -> Word {
    x.0.map(|v| v.to_canonical_u64())
}
fn put(h: &mut Sha384, x: E) {
    for v in raw(x) {
        h.update(v.to_le_bytes());
    }
}

fn matrix() -> &'static [u64] {
    static DATA: OnceLock<Vec<u64>> = OnceLock::new();
    DATA.get_or_init(|| {
        let mut a = Vec::with_capacity(ROWS * WIDTH);
        for k in 0u64.. {
            let mut h = Sha384::new();
            h.update(b"KP/BYTE-MATRIX/1");
            h.update(k.to_le_bytes());
            for &w in h.finalize().as_chunks::<8>().0 {
                let v = u64::from_le_bytes(w);
                if v < Q {
                    a.push(v);
                }
                if a.len() == ROWS * WIDTH {
                    return a;
                }
            }
        }
        unreachable!()
    })
}
fn residue(x: i128) -> u64 {
    x.rem_euclid(Q as i128) as u64
}
fn commit_image(digits: &[u8]) -> Vec<u8> {
    let a = matrix();
    let mut bytes = vec![0; packet::IMAGE];
    // The exact dot products fit 86 bits. Work on eight adjacent
    // columns to reuse each row of the public matrix across columns.
    bytes
        .par_chunks_exact_mut(8 * ROWS * 8)
        .enumerate()
        .for_each(|(g, out)| {
            let block = &digits[g * 8 * WIDTH..][..8 * WIDTH];
            for (i, row) in a.as_chunks::<WIDTH>().0.iter().enumerate() {
                let mut sums = [0u128; 8];
                for (k, &x) in row.iter().enumerate() {
                    for (j, t) in sums.iter_mut().enumerate() {
                        *t += x as u128 * block[j * WIDTH + k] as u128;
                    }
                }
                for (j, t) in sums.iter().enumerate() {
                    let off = 8 * (j * ROWS + i);
                    out[off..off + 8].copy_from_slice(&((*t % (Q as u128)) as u64).to_le_bytes());
                }
            }
        });
    bytes
}
pub(super) struct Columns {
    digits: Zeroizing<Vec<u8>>,
    image: Vec<u8>,
    digest: [u8; 48],
    local: [F; 8],
}
impl Columns {
    pub(super) fn commit(table: &[F], local: [F; 8]) -> Result<Self> {
        ensure!(table.len() == SIDE * SIDE);
        let start = Instant::now();
        let mut digits = Zeroizing::new(vec![0; WIDTH * SIDE]);
        for (chunk, col) in table
            .as_chunks::<SIDE>()
            .0
            .iter()
            .zip(digits.as_chunks_mut::<WIDTH>().0.iter_mut())
        {
            for (x, b) in chunk
                .iter()
                .zip(col[..DATA].as_chunks_mut::<8>().0.iter_mut())
            {
                b.copy_from_slice(&x.to_canonical_u64().to_le_bytes());
            }
            getrandom::fill(&mut col[DATA..]).map_err(|_| anyhow::anyhow!("column entropy"))?;
        }
        let image = commit_image(&digits);
        let mut h = Sha384::new();
        h.update(b"KP/BYTE-COLUMNS/1");
        h.update(&image);
        let digest = h.finalize().into();
        eprintln!(
            "byte_columns=committed side={SIDE} rows={ROWS} width={WIDTH} image={} commit_us={}",
            image.len(),
            start.elapsed().as_micros()
        );
        Ok(Self {
            digits,
            image,
            digest,
            local,
        })
    }
    pub(super) fn seal(&self) -> [F; 8] {
        from_fn(|i| {
            let mut b = [0; 8];
            b[..6].copy_from_slice(&self.digest[6 * i..6 * i + 6]);
            F::from_canonical_u64(u64::from_le_bytes(b))
        })
    }
    pub(super) fn same(&self, table: &[F], local: [F; 8]) -> bool {
        self.local == local
            && table.len() == SIDE * SIDE
            && table
                .as_chunks::<SIDE>()
                .0
                .iter()
                .zip(self.digits.as_chunks::<WIDTH>().0.iter())
                .all(|(chunk, col)| {
                    chunk
                        .iter()
                        .zip(col[..DATA].as_chunks::<8>().0.iter())
                        .all(|(v, b)| v.to_canonical_u64().to_le_bytes() == *b)
                })
    }
}

// Low ten variables within a column. None of the random tail contributes.
// All entries are signed representatives. Reconstruct a word by Horner.
fn linear(z: &[i64], beta: &[E]) -> E {
    debug_assert_eq!(z.len(), WIDTH);
    debug_assert_eq!(beta.len(), SIDE);
    let base = F::from_canonical_u64(256);
    z[..DATA]
        .as_chunks::<8>()
        .0
        .iter()
        .zip(beta)
        .map(|(chunk, &w)| {
            let a = chunk
                .iter()
                .rev()
                .fold(F::ZERO, |a, &b| a * base + F::from_noncanonical_i64(b));
            E::from(a) * w
        })
        .sum()
}
fn combined(masks: &[i64], beta: &[E]) -> E {
    let omega = QuadraticExtension([F::ZERO, F::ONE]);
    let mut y = E::ZERO;
    let mut power = E::ONE;
    for i in 0..8 {
        let lo = linear(&masks[i * WIDTH..][..WIDTH], beta);
        let hi = linear(&masks[(i + 8) * WIDTH..][..WIDTH], beta);
        y += power * (lo + omega * hi);
        power *= E::from(F::from_canonical_u64(256));
    }
    y
}
fn public_context(p: &[F], t: &Tape, q: &Query, msg: &[E]) -> [u8; 48] {
    let mut h = Sha384::new();
    h.update(b"KP/BYTE-PREFIX/1");
    for v in p.iter().chain(&t.digest) {
        h.update(v.to_canonical_u64().to_le_bytes());
    }
    for &x in t
        .rounds
        .iter()
        .flatten()
        .chain(&t.wires)
        .chain([&q.target])
        .chain(msg)
    {
        put(&mut h, x);
    }
    h.finalize().into()
}
fn draw(h: [u8; 48]) -> Result<E> {
    for k in 0u64..32 {
        let mut d = Sha384::new();
        d.update(b"KP/BYTE-DRAW/1");
        d.update(h);
        d.update(k.to_le_bytes());
        let [a, b]: Word = from_fn(|i| {
            u64::from_le_bytes(d.clone().finalize()[8 * i..8 * i + 8].try_into().unwrap())
        });
        if a < Q && b < Q && (a | b) != 0 {
            return Ok(QuadraticExtension([
                F::from_canonical_u64(a),
                F::from_canonical_u64(b),
            ]));
        }
    }
    anyhow::bail!("no canonical opening challenge")
}
fn challenge(s: &Statement, masks: &[i64], beta: &[E]) -> Result<E> {
    let mut h = Sha384::new();
    h.update(b"KP/BYTE-CHALLENGE/1");
    h.update(s.context);
    h.update(s.digest);
    for a in s.point.iter().chain([&s.value]).flatten() {
        h.update(a.to_le_bytes());
    }
    // Each product has magnitude below 2^112. The sum fits in i128.
    let data = matrix();
    let t: Vec<_> = masks
        .par_chunks_exact(WIDTH)
        .flat_map_iter(|mask| {
            data.as_chunks::<WIDTH>().0.iter().map(move |row| {
                residue(
                    row.iter()
                        .zip(mask)
                        .map(|(&a, &v)| a as i128 * v as i128)
                        .sum(),
                )
            })
        })
        .collect();
    for x in t {
        h.update(x.to_le_bytes());
    }
    put(&mut h, combined(masks, beta));
    draw(h.finalize().into())
}
fn mask(rng: &mut ChaCha20Rng) -> i64 {
    use rand::Rng;
    // The interval has slightly more than 2^48 elements. Discard the
    // excess before shifting. Neither the limit nor the draw uses X.
    loop {
        let r = (rng.next_u64() >> 15) as i64;
        if r < 2 * (BOUND + J) {
            return r - (BOUND + J);
        }
    }
}
fn shifted(z: &mut [i64], digits: &[u8], alpha: &[E], lambda: E) -> bool {
    let weights: Vec<[u8; LANES]> = alpha
        .iter()
        .map(|&x| {
            let [lo, hi] = raw(lambda * x);
            (lo as u128 | (hi as u128) << 64).to_le_bytes()
        })
        .collect();
    z.par_chunks_exact_mut(WIDTH)
        .enumerate()
        .for_each(|(j, out)| {
            for (v, w) in digits.as_chunks::<WIDTH>().0.iter().zip(&weights) {
                let c = w[j] as i64;
                for (o, &a) in out.iter_mut().zip(v) {
                    *o += c * a as i64;
                }
            }
        });
    // Reject the whole sample. Never trim a coordinate or emit a partial row.
    z.iter().fold(0u64, |a, &v| a | ((v + BOUND) as u64)) < 1 << 48
}
fn response(s: &Statement, c: &Columns, point: &[E; 20]) -> Result<(Vec<u8>, usize)> {
    let (lo, hi) = point.split_at(10);
    let (beta, alpha) = (chi(lo), chi(hi));
    let mut rng =
        ChaCha20Rng::try_from_rng(&mut SysRng).map_err(|_| anyhow::anyhow!("response entropy"))?;
    for attempt in 1..=64 {
        let mut z = Zeroizing::new(
            (0..LANES * WIDTH)
                .map(|_| mask(&mut rng))
                .collect::<Vec<_>>(),
        );
        let lambda = challenge(s, &z, &beta)?;
        if !shifted(&mut z, &c.digits, &alpha, lambda) {
            continue;
        }
        let mut body = Vec::with_capacity(packet::BODY);
        body.extend(&c.image);
        for x in raw(lambda) {
            body.extend(x.to_le_bytes());
        }
        for &v in &*z {
            body.extend_from_slice(&(v + BOUND).to_le_bytes()[..6]);
        }
        ensure!(body.len() == packet::BODY);
        return Ok((body, attempt));
    }
    anyhow::bail!("opening rejection limit")
}

// The diagnostic wallet executable has a separate stdin-only mode.
// No vector, commitment randomness, opening or transcript is written to disk.
#[cfg(not(test))]
fn child(buf: &[u8]) -> Result<()> {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let mut child = Command::new(std::env::current_exe()?)
        .arg("check-column-equation")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let sent = child
        .stdin
        .take()
        .ok_or_else(|| anyhow::anyhow!("reader pipe"))?
        .write_all(buf);
    let report = child.wait_with_output()?;
    sent?;
    ensure!(
        report.status.success() && report.stdout == b"equation=checked\n",
        "independent column process"
    );
    Ok(())
}
#[cfg(test)]
fn changed(s: &Statement, body: &[u8], buf: &[u8]) -> Result<()> {
    let mut count = 0;
    for j in [
        0,
        packet::IMAGE - 1,
        packet::IMAGE,
        packet::IMAGE + 8,
        packet::IMAGE + 16,
        body.len() - 1,
    ] {
        let mut bad = body.to_vec();
        bad[j] ^= 1;
        // Re-encode after each change so the frame checksum is valid.
        ensure!(
            packet::check(&s.frame(bad)?, Some(s)).is_err(),
            "changed column opening"
        );
        count += 1;
    }
    for j in 0..4 {
        let mut p = *s;
        match j {
            0 => p.context[1] ^= 1,
            1 => p.digest[0] ^= 1,
            2 => p.point[19][1] ^= 1,
            _ => p.value[0] ^= 1,
        }
        ensure!(
            packet::check(&p.frame(body.to_vec())?, Some(&p)).is_err(),
            "changed input"
        );
        count += 1;
    }
    ensure!(packet::check(&buf[..buf.len() - 1], Some(s)).is_err());
    let mut trailing = buf.to_vec();
    trailing.push(0);
    ensure!(packet::check(&trailing, Some(s)).is_err());
    eprintln!("column_negative_checks={}", count + 2);
    Ok(())
}

#[path = "seven.rs"]
mod seven;
pub(super) fn audit(
    p: &[F],
    t: &Tape,
    q: &Query,
    v: &Secret,
    msg: &[E],
    point: &[E; 20],
    value: E,
) -> Result<()> {
    ensure!(p.len() == P && msg.len() == 39 && t.digest == v.columns.seal());
    let s = Statement {
        context: public_context(p, t, q, msg),
        digest: v.columns.digest,
        point: point.map(raw),
        value: raw(value),
    };
    // Independent local arithmetic for the alternative cyclotomic layout.
    seven::check::<16>(
        v.encoded.0.iter().map(|x| x.to_canonical_u64()),
        s.point,
        s.value,
    )
    .map_err(anyhow::Error::msg)?;
    let start = Instant::now();
    let (body, attempts) = response(&s, &v.columns, point)?;
    #[cfg(test)]
    let original = Zeroizing::new(body.clone());
    let bytes = s.frame(body)?;
    let produced = start.elapsed().as_micros();
    packet::check(&bytes, Some(&s))?;
    let read = start.elapsed().as_micros() - produced;
    #[cfg(not(test))]
    child(&bytes)?;
    #[cfg(test)]
    changed(&s, &original, &bytes)?;
    eprintln!(
        "column_equation=ok ring_replay=ok body={} frame={} limit=610 attempts={attempts} produce_us={produced} read_us={read} external_process={} authorized=false",
        packet::BODY,
        bytes.len(),
        !cfg!(test)
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_bounds_and_tensor_digit_order() -> Result<()> {
        assert_eq!(residue(-(Q as i128) - 2), Q - 2);
        let mut rng =
            ChaCha20Rng::try_from_rng(&mut SysRng).map_err(|_| anyhow::anyhow!("entropy"))?;
        for _ in 0..8192 {
            assert!((-(BOUND + J)..BOUND + J).contains(&mask(&mut rng)));
        }
        let mut words = Zeroizing::new(vec![0i64; WIDTH * LANES]);
        words[7] = -1;
        words[(LANES - 1) * WIDTH + 8] = 1;
        words[DATA] = 1;
        let mut beta = vec![E::ZERO; SIDE];
        beta[0] = E::ONE;
        beta[1] = E::TWO;
        let pow = F::from_canonical_u64(1 << 56);
        assert_eq!(
            combined(&words, &beta),
            QuadraticExtension([-pow, pow + pow])
        );
        let mut temp = vec![BOUND - 1; WIDTH];
        assert!(shifted(&mut temp, &vec![0; WIDTH], &[E::ONE], E::ONE));
        assert!(!shifted(&mut temp, &vec![1; WIDTH], &[E::ONE], E::ONE));
        Ok(())
    }
}
