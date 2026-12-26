#!/usr/bin/env python3
"""Compare the checkout's q77 challenge tapes with the frozen model and Lean.

Run with Python 3.11+, Cargo (the locked zeroize dependency cached) and Lake.
The temporary package uses fastpq_isi itself, with a separate build directory.
"""

from hashlib import sha3_256
import json
from pathlib import Path
import struct
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import zk_semantic_profile_reference as reference  # noqa: E402


HARNESS = r"""
//! Exercise the public Rust tape owner on both derived and supplied bytes.
use fastpq_isi::compact_challenge::{RawTapeMessageV1, RawTapeRoundV1, RawTapeV1};
use fastpq_isi::keccak256::Shake256V1;
use std::io::{self, BufRead};

fn bytes(hex: &str) -> Vec<u8> {
    assert!(hex.len().is_multiple_of(2));
    hex.as_bytes().chunks_exact(2).map(|pair|
        u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()
    ).collect()
}

fn main() {
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        let mut fields = line.split_whitespace();
        let round = RawTapeRoundV1::new(fields.next().unwrap().parse().unwrap()).unwrap();
        let raw = bytes(fields.next().unwrap());
        let tape = if let Some(prefix) = fields.next() {
            let mut state = Shake256V1::new();
            state.update(&bytes(prefix));
            RawTapeV1::derive(round, &state, &bytes(fields.next().unwrap()))
        } else {
            RawTapeV1::from_bytes(round, &raw)
        };
        assert!(fields.next().is_none());
        match tape.and_then(|t| {
            assert_eq!(t.round(), round);
            assert_eq!(t.as_bytes(), raw);
            t.decode()
        }) {
            Ok(RawTapeMessageV1::Dummy) => print!("Dummy"),
            Ok(RawTapeMessageV1::Fields(values)) => {
                print!("Fields");
                for w in values.into_iter().flatten() { print!(" {w}"); }
            }
            Ok(RawTapeMessageV1::Queries(indices)) => {
                print!("Queries");
                for q in indices { print!(" {q}"); }
            }
            Err(e) => print!("{e:?}"),
        }
        println!();
    }
}
"""


def cases():
    """Yield each input with a reference reply or a boundary case's expected variant."""
    spec = json.loads((ROOT / "specs/zk_primitive_workloads.json").read_text())
    fixture = spec["semantic_profiles"]["shared_transcript"]["known_answers"]
    frozen = json.loads((ROOT / fixture["fixture"]).read_text())
    if frozen != json.loads(reference.fixture_text(spec)):
        raise ValueError("frozen transcript differs from the semantic profile reference")
    inputs = fixture["inputs"]
    model = reference.TranscriptModel(
        reference.transcript_profile(spec), inputs["catalog"], inputs["relation"],
        inputs["layout"], bytes.fromhex(inputs["statement_hex"]),
    )
    if len(frozen["rounds"]) != 10 or sum(model.tapes) != 30_920:
        raise ValueError("expected the ten q77 tapes")
    for i, row in enumerate(frozen["rounds"], 1):
        body = model.body(4, 0, i, 0, 0, model.tapes[i - 1], [model.predecessor])
        tape = model.challenge()
        if row["round"] != i or sha3_256(tape).hexdigest() != row["tape_sha3_256"]:
            raise ValueError(f"tape mismatch at round {i}")
        if i < 10:
            link = model.commit(bytes.fromhex(row["commitment_hex"]))
            if link.hex() != row["chain_sha3_256"]:
                raise ValueError(f"chain mismatch at round {i}")
        if i == 1:
            reply = "Dummy"
        elif i == 10:
            reply = "Queries " + " ".join(map(str, model.queries(tape)))
        else:
            values = [model.ood_point(tape)] if i == 3 else model.fields(tape, 923 if i == 2 else 1)
            reply = "Fields " + " ".join(str(limb) for field in values for limb in field)
        yield f"frozen-{i}", i, tape, reply, (model.prefix, body)
        yield f"short-{i}", i, tape[:-1], "Length", ()
        yield f"long-{i}", i, tape + b"\x00", "Length", ()

    def words(name, i, raw, tag):
        tape = struct.pack(f"<{len(raw)}Q", *raw)
        if len(tape) != model.tapes[i - 1]:
            raise ValueError(f"wrong boundary fixture length for {name}")
        return name, i, tape, tag, ()

    p, top = model.modulus, 2**64 - 1
    yield words("dummy-all-rejected", 1, [top] * 4, "Dummy")
    for i in range(2, 10):
        quota = model.tapes[i - 1] // 8 - 6
        good = [p - 1, 17, 0, 99] + list(range(quota - 4))
        yield words(f"six-skips-{i}", i, [p, top, p + 1] + good[:2] + [top] * 3 + good[2:], "Fields")
        yield words(f"seven-skips-{i}", i, good[:-1] + [p] * 7, "Exhausted")
    yield words("base-ood", 3, [top, p - 1, 0, p, 0, 0, 1, 2, 3, 4], "BaseOod")
    yield words("last-limb-nonbase", 3, [0, 0, 0, 1] + [0] * 6, "Fields")
    yield words("base-lambda", 4, [0] * 10, "Fields")
    # Position p-1 consumes one canonical draw but lies at the excluded cutoff.
    domain = model.values["evaluation_rows"]
    yield words("reverse-cutoff", 10, [top] * 6 + [p - 1] * 10 + list(reversed(range(77))), "Queries")
    yield words("late-77th", 10, [domain] * 10 + list(range(77)) + [top] * 6, "Queries")
    yield words("first-77", 10, list(reversed(range(93))), "Queries")
    yield words("only-86", 10, list(range(86)) + [p] * 7, "Exhausted")
    yield words("unused-suffix", 10, [p - 1] * 11 + list(range(1, 83)), "Exhausted")
    yield words("one-residue", 10, [domain * j for j in range(93)], "Exhausted")


def main():
    """Compile the local crate and compare each complete response in Lean."""
    with tempfile.TemporaryDirectory(prefix="fastpq-challenges-") as temp:
        work = Path(temp)
        (work / "src").mkdir()
        (work / "src/main.rs").write_text(HARNESS)
        (work / "Cargo.lock").write_bytes((ROOT / "Cargo.lock").read_bytes())
        dependency = json.dumps(str(ROOT / "crates/fastpq_isi"))
        manifest = work / "Cargo.toml"
        manifest.write_text(
            '[package]\nname = "challenge-replay"\nversion = "0.1.0"\nedition = "2024"\n'
            f'[dependencies]\nfastpq_isi = {{ path = {dependency} }}\n'
        )
        samples = list(cases())
        requests = "".join(
            " ".join([str(i), raw.hex(), *(frame.hex() for frame in frames)]) + "\n"
            for _, i, raw, _, frames in samples
        )
        # A single reply can fill the output pipe while the parent is
        # still writing later tapes. Let the harness read at its own pace.
        request_path = work / "requests.txt"
        request_path.write_text(requests, encoding="ascii")
        with request_path.open("rb") as stream:
            result = subprocess.run(
                ["cargo", "run", "--quiet", "--offline", "--manifest-path", str(manifest),
                 "--target-dir", str(work / "target")],
                stdin=stream, text=True, stdout=subprocess.PIPE, check=True, cwd=ROOT,
            )
        data, trace = work / "raw.bin", work / "rust.txt"
        with data.open("wb") as tapes, trace.open("w") as rows:
            for sample, reply in zip(samples, result.stdout.splitlines(), strict=True):
                name, i, raw, expected, frames = sample
                if (reply if frames else reply.split()[0]) != expected:
                    raise ValueError(f"{name}: Rust reply disagrees with the reference or boundary case")
                tapes.write(raw)
                print(name, i, len(raw), reply, file=rows)
        lean = ROOT / "formal/lean"
        subprocess.run(["lake", "build", "Fastpq.Security.InteractiveLines"], cwd=lean, check=True)
        subprocess.run(
            ["lake", "env", "lean", "--run", "tools/FastpqChallengeReplay.lean", str(data), str(trace)],
            cwd=lean, check=True,
        )


if __name__ == "__main__":
    main()
