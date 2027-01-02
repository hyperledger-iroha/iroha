//! Test-only canonical reconstruction of a routed query. The final
//! public graph value is derived locally. The three masked equations
//! are checked here. This reader cannot authorize a transfer.
use super::*;
const TIGHT: usize = BODY - 8 * 16;
const START: usize = P * 8 + 48;
const PACKET: usize = orbit::image::WIDTH * 8;
const OFFSET: usize = TIGHT + 2 * 6 * 16;
const SIZE: usize = OFFSET + PACKET + 48;
struct Image {
    rows: orbit::image::Cubics,
    seal: [F; 8],
}
const MAX: usize = SIZE + 80;
const _: () = assert!(SIZE == 5032 && TRANSCRIPT + 64 + PACKET + 48 == 3792);

#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::SinglePointRequestV1")]
struct Request {
    version: u8,
    body: Vec<u8>,
}

fn encode_query(p: &[F], t: &Tape, m: &point::Messages, gap: &narrow::Frame) -> Result<Vec<u8>> {
    let b = &gap.query;
    ensure!(p.len() == P + 28);
    let _guard = WireLayoutGuard::enter(WireLayout::Compact);
    ensure!(
        t.digest == gap.shifts.digest() && gap.shifts == shift::Public::derive(p, gap.shifts.inner)
    );
    // The inner seal takes the same six-byte limbs as the old digest.
    let mut carried = t.clone();
    carried.digest = gap.shifts.inner;
    let v = encode(&p[..P], &carried, m, &b.seal)?;
    let PublicRequest { mut body, version } = norito::decode_canonical_with_limits(
        &v,
        DecodeLimits::new(BODY, MAX_BYTES, MAX_BYTES, 4 * MAX_BYTES, 8),
    )?;
    ensure!(version == 1 && body.len() == BODY);
    // Only the body is shared. No nested Norito frame travels.
    for i in (0..8).rev() {
        let pos = START + 16 * (i * D + D - 1);
        ensure!(body[pos..pos + 16] == [0; 16]);
        body.drain(pos..pos + 16);
    }
    ensure!(body.len() == TIGHT);
    for half in p[P..].chunks_exact(14) {
        for &x in &half[..12] {
            body.extend(x.to_canonical_u64().to_le_bytes());
        }
    }
    ensure!(body.len() == OFFSET);
    ensure!(narrow::prefix(&t.rounds) == b.seed, "wrong public tape");
    for x in gap.image.iter().flatten().flat_map(|x| x.0) {
        body.extend(x.to_canonical_u64().to_le_bytes());
    }
    for x in gap.functional.seal {
        let v = x.to_canonical_u64();
        ensure!(v < 1 << 48);
        body.extend_from_slice(&v.to_le_bytes()[..6]);
    }
    ensure!(body.len() == SIZE);
    Ok(to_bytes_bounded(&Request { version: 1, body }, MAX)?)
}

fn decode(bytes: &[u8]) -> Result<(Parsed, [[E; 6]; 2], Image)> {
    ensure!((SIZE..=MAX).contains(&bytes.len()));
    let _guard = WireLayoutGuard::enter(WireLayout::Compact);
    let frame: Request =
        norito::decode_canonical_with_limits(bytes, DecodeLimits::new(SIZE, MAX, MAX, 4 * MAX, 8))?;
    ensure!(frame.version == 1 && frame.body.len() == SIZE);
    ensure!(to_bytes_bounded(&frame, MAX)? == bytes);
    let (prefix, mut s) = frame.body.split_at(TIGHT);
    let mut prefix = prefix.to_vec();
    for i in 0..8 {
        let pos = START + 16 * (i * D + D - 1);
        prefix.splice(pos..pos, [0; 16]);
    }
    let mut x = [[E::ZERO; 6]; 2];
    for v in x.iter_mut().flatten() {
        *v = read_ext(&mut s)?;
    }
    let mut rows = [[E::ZERO; 4]; 3];
    for v in rows.iter_mut().flatten() {
        *v = read_ext(&mut s)?;
    }
    ensure!(s.len() == 48);
    let mut seal = [F::ZERO; 8];
    for (dst, part) in seal.iter_mut().zip(s.chunks_exact(6)) {
        let mut word = [0; 8];
        word[..6].copy_from_slice(part);
        *dst = F::from_canonical_u64(u64::from_le_bytes(word));
    }
    ensure!(x[0] != x[1]);
    ensure!(x.iter().flatten().all(|&t| t != E::ZERO && t != E::ONE));
    let common = to_bytes_bounded(
        &PublicRequest {
            version: 1,
            body: prefix,
        },
        MAX_BYTES,
    )?;
    Ok((parse(&common)?, x, Image { rows, seal }))
}

pub(in crate::recursive::whole) struct Decoded {
    pub(in crate::recursive::whole) public: Vec<F>,
    pub(in crate::recursive::whole) tape: Tape,
    pub(in crate::recursive::whole) messages: point::Messages,
    pub(in crate::recursive::whole) frame: narrow::Frame,
    pub(in crate::recursive::whole) target: E,
    statement: Statement,
}

pub(in crate::recursive::whole) fn restore(
    plan: &Plan,
    occupied: usize,
    child: &[F],
    bytes: &[u8],
    read: impl Fn([E; 6]) -> E,
) -> Result<Decoded> {
    let (
        Parsed {
            public,
            mut tape,
            messages,
            split,
        },
        x,
        image,
    ) = decode(bytes)?;
    ensure!(child == public);
    crate::relation::Statement::parse(&public)?;
    let mut p = public.to_vec();
    for half in x {
        p.extend(half.into_iter().chain([read(half)]).flat_map(|c| c.0));
    }
    let shifts = shift::Public::derive(&p, tape.digest);
    tape.digest = shifts.digest();
    let q = plan.query(&p, &tape)?;
    let v = point::reduce(&public, &tape, &q, &messages)?;
    let s = Statement {
        public,
        source: tape.digest,
        point: v.point,
        y: v.value,
    };
    let query = narrow::Query::derive(&p, &s, split, narrow::prefix(&tape.rounds))?;
    let frame = narrow::Frame::restore(&s, query, image.rows, shifts, occupied, image.seal)?;
    ensure!(
        encode_query(&p, &tape, &messages, &frame)? == bytes,
        "canonical parent restoration"
    );
    Ok(Decoded {
        public: p,
        tape,
        messages,
        frame,
        target: q.target,
        statement: s,
    })
}

pub(in crate::recursive::whole) fn replay_route(
    plan: &Plan,
    p: &[F],
    t: &Tape,
    m: &point::Messages,
    gap: &narrow::Frame,
    occupied: usize,
    read: impl Fn([E; 6]) -> E,
) -> Result<Vec<u8>> {
    let b = &gap.query;
    let bytes = encode_query(p, t, m, gap)?;
    let rebuilt = restore(plan, occupied, &p[..P], &bytes, &read)?;
    let s = rebuilt.statement;
    let image = rebuilt.frame.image;
    ensure!(
        p == rebuilt.public
            && &rebuilt.frame.query == b
            && image == gap.image
            && rebuilt.frame.functional == gap.functional
            && rebuilt.frame.shifts == gap.shifts
            && rebuilt.frame.translated.0 == gap.translated.0
            && t.digest == rebuilt.tape.digest
            && t.rounds == rebuilt.tape.rounds
            && t.wires == rebuilt.tape.wires
            && m.0 == rebuilt.messages.0
    );
    process(
        &p[..P],
        &bytes,
        &b.trace(p, &s, &image, occupied, &gap.shifts, gap.functional.seal)?,
    )?;
    let mut wrong = [F::ZERO; P];
    wrong.copy_from_slice(&p[..P]);
    wrong[P - 1] += F::ONE;
    ensure!(
        public_trace(&statement_id(&wrong), &mut &bytes[..], |_, _| panic!(
            "wrong statement"
        ))
        .is_err()
    );
    ensure!(decode(&bytes[1..]).is_err());
    let mut extended = bytes.clone();
    extended.push(0);
    ensure!(decode(&extended).is_err());
    let _guard = WireLayoutGuard::enter(WireLayout::Compact);
    let mut malformed: Request = norito::decode_canonical_with_limits(
        &bytes,
        DecodeLimits::new(SIZE, MAX, MAX, 4 * MAX, 8),
    )?;
    let good = malformed.body.clone();
    for i in 0..8 {
        malformed.body.copy_from_slice(&good);
        malformed.body[OFFSET + PACKET + 6 * i] ^= 1;
        let (_, _, new) = decode(&to_bytes_bounded(&malformed, MAX)?)?;
        ensure!(new.seal != gap.functional.seal && new.rows == gap.image);
        let derived =
            orbit::scalar::functional::derive(b, &s, &image, &gap.shifts.coins, occupied, new.seal);
        ensure!(
            derived
                .words()
                .skip(12)
                .take(4)
                .ne(gap.functional.words().skip(12).take(4))
        );
    }
    eprintln!("single_frame changed_seal_limbs=8 bytes=48 changed_point=true opened=false");
    for j in 0..12 {
        for x in [0u8, 1] {
            malformed.body.copy_from_slice(&good);
            let i = TIGHT + 16 * j;
            malformed.body[i..i + 16].fill(0);
            malformed.body[i] = x;
            ensure!(decode(&to_bytes_bounded(&malformed, MAX)?).is_err());
        }
    }
    malformed.body.copy_from_slice(&good);
    malformed.body.copy_within(TIGHT..TIGHT + 96, TIGHT + 96);
    ensure!(decode(&to_bytes_bounded(&malformed, MAX)?).is_err());
    malformed.body.copy_from_slice(&good);
    malformed.body[TIGHT..TIGHT + 8].fill(255);
    ensure!(decode(&to_bytes_bounded(&malformed, MAX)?).is_err());
    // Restore the original public input and both carries for each
    // altered inner seal, including the derived outer digest and tape.
    for j in 0..8 {
        malformed.body.copy_from_slice(&good);
        malformed.body[P * 8 + 6 * j] ^= 1;
        let changed = to_bytes_bounded(&malformed, MAX)?;
        ensure!(
            restore(plan, occupied, &p[..P], &changed, &read).is_err(),
            "shifted seal accepted"
        );
    }
    // Parse a fresh frame for each prefix change. Hold the remaining
    // query inputs fixed to isolate the dependency on each seed word.
    for j in 0..28 {
        malformed.body.copy_from_slice(&good);
        let i = START + 8 * j;
        let word = &mut malformed.body[i..i + 8];
        let x = F::from_canonical_u64(u64::from_le_bytes(word[..].try_into()?));
        ensure!(x == b.seed[j]);
        word.copy_from_slice(&(x + F::ONE).to_canonical_u64().to_le_bytes());
        let (parsed, _, changed) = decode(&to_bytes_bounded(&malformed, MAX)?)?;
        let mut expected = b.seed;
        expected[j] += F::ONE;
        let seed = narrow::prefix(&parsed.tape.rounds);
        ensure!(seed == expected);
        ensure!(
            narrow::Query::derive(p, &s, b.seal, seed)
                .and_then(|q| q.verify_image(&s, &changed.rows))
                .is_err()
        );
        malformed.body[i..i + 8].copy_from_slice(&F::ORDER.to_le_bytes());
        ensure!(decode(&to_bytes_bounded(&malformed, MAX)?).is_err());
    }
    for j in 0..orbit::image::WIDTH {
        malformed.body.copy_from_slice(&good);
        let start = OFFSET + j * 8;
        let word = &mut malformed.body[start..start + 8];
        let value = F::from_canonical_u64(u64::from_le_bytes(word[..].try_into()?)) + F::ONE;
        word.copy_from_slice(&value.to_canonical_u64().to_le_bytes());
        let (parsed, _, changed) = decode(&to_bytes_bounded(&malformed, MAX)?)?;
        ensure!(
            narrow::Query::derive(p, &s, b.seal, narrow::prefix(&parsed.tape.rounds))
                .and_then(|q| q.verify_image(&s, &changed.rows))
                .is_err(),
            "changed image accepted"
        );
        malformed.body[start..start + 8].copy_from_slice(&F::ORDER.to_le_bytes());
        ensure!(decode(&to_bytes_bounded(&malformed, MAX)?).is_err());
    }
    eprintln!(
        "cubic_image bytes={PACKET} equations=3 changed=24 noncanonical=24 prefix_changes=28 prefix_noncanonical=28 source_opening=false"
    );
    eprintln!(
        "route_replay request={} body={SIZE} inline=3792 carry=192 omitted=128 reconstructed=32 reads=2 authentication_pending=true",
        bytes.len()
    );
    eprintln!(
        "shifted_frame bytes={} changed_seals=8 source_words_sent=0 private_masks_sent=0 public_opening=false",
        bytes.len()
    );
    Ok(bytes)
}

// This runs only in the test executable. An independent process reconstructs
// the plan from the compiled relation. The first two rounds supply the seed. Three
// translated cubics accompany the transcript. No raw remainder, mask,
// salt, commitment preimage or assignment crosses the pipe.
fn statement_id(public: &[F]) -> String {
    let mut h = Sha384::new();
    h.update(b"KP/ROUTE/STATEMENT/1");
    for x in public {
        h.update(x.to_canonical_u64().to_le_bytes());
    }
    h.finalize().iter().map(|x| format!("{x:02x}")).collect()
}

pub(in crate::recursive::whole) fn public_trace(
    expected: &str,
    input: &mut impl Read,
    graph: impl FnOnce(&[F], &[u8]) -> Result<String>,
) -> Result<String> {
    let mut bytes = Vec::with_capacity(MAX + 1);
    input.take((MAX + 1) as u64).read_to_end(&mut bytes)?;
    let (parsed, _, _) = decode(&bytes)?;
    ensure!(
        statement_id(&parsed.public) == expected,
        "unexpected statement or key"
    );
    graph(&parsed.public, &bytes)
}

pub(in crate::recursive::whole) fn replay_public(
    plan: &Plan,
    occupied: usize,
    public: &[F],
    bytes: &[u8],
    read: impl Fn([E; 6]) -> E,
) -> Result<String> {
    let d = restore(plan, occupied, public, bytes, read)?;
    d.frame.query.trace(
        &d.public,
        &d.statement,
        &d.frame.image,
        occupied,
        &d.frame.shifts,
        d.frame.functional.seal,
    )
}

fn process(public: &[F], bytes: &[u8], expected: &str) -> Result<()> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "recursive::whole::measure::route::layout::public_query_reader",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("KP_TEST_PUBLIC_STATEMENT", statement_id(public))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let result = child
        .stdin
        .take()
        .ok_or_else(|| anyhow::anyhow!("public query pipe"))
        .and_then(|mut pipe| Ok(pipe.write_all(bytes)?));
    let out = child.wait_with_output()?;
    result?;
    ensure!(out.status.success(), "separate query process failed");
    let line = format!("quartic_trace={expected}");
    let stderr = std::str::from_utf8(&out.stderr)?;
    ensure!(
        stderr
            .lines()
            .filter(|s| s.starts_with("quartic_trace="))
            .eq([line.as_str()]),
        "public query disagreement"
    );
    eprintln!(
        "quartic_reader matched=true request={} graph_rebuilt=true image_verified=true private_inputs=0 authentication_pending=true",
        bytes.len()
    );
    Ok(())
}

#[test]
fn bounded_reader_rejects_before_graph_construction() {
    for n in [0, SIZE - 1, MAX + 1, 2 * MAX] {
        let bytes = vec![0u8; n];
        let mut input = &bytes[..];
        assert!(
            public_trace("", &mut input, |_, _| panic!(
                "unexpected graph construction"
            ))
            .is_err()
        );
        assert_eq!(input.len(), n.saturating_sub(MAX + 1));
    }
    let mut a = [F::ZERO; P];
    let x = statement_id(&a);
    a[P - 1] = F::ONE;
    assert_ne!(x, statement_id(&a));
}
