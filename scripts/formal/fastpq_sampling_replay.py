#!/usr/bin/env python3
"""Replay the compiled Rust sampler and all three q77 arrays in Lean.

The harness supplies a finite RNG, the plan fields and the error wrapper.
Cargo needs the checkout's locked zeroize version cached for offline use.
"""

from pathlib import Path
import shutil
import subprocess
import tempfile
import tomllib

from sumeragi_rust_source import _declaration, _source_code, read_body

ROOT = Path(__file__).resolve().parents[2]
BACKEND = ROOT / "crates/fastpq_prover/src/backend.rs"
REPLAY = BACKEND.with_suffix("") / "deep_masked_replay.rs"

HARNESS = r"""
//! Run the extracted sampler on finite word streams.
#[allow(dead_code)] // The sampler uses zeroed, not the unrelated from_slice constructor.
mod secret_polynomial;
use secret_polynomial::SecretPolynomial;
#[derive(Debug)]
enum Error { InvalidTraceShape { details: String }, Draw(&'static str) }
type Result<T> = std::result::Result<T, Error>;
fn invalid(detail: &'static str) -> Error { Error::Draw(detail) }
struct MaskedReplayPlan {
    width: usize, rows: usize, trace_mask: usize, quotient_mask: usize, entropy_attempts: usize,
}
#[derive(Clone, Copy, Default)]
struct GoldilocksFp4V1 { coefficients: [u64; 4] }
type F = GoldilocksFp4V1;
struct ReplayEntropy {
    trace: SecretPolynomial<u64>, quotient: SecretPolynomial<F>, composition: SecretPolynomial<F>,
}
trait TryCryptoRng {
    fn try_next_u64(&mut self) -> std::result::Result<u64, ()>;
}
struct Cursor {
    words: std::vec::IntoIter<u64>,
    calls: usize,
}
impl TryCryptoRng for Cursor {
    fn try_next_u64(&mut self) -> std::result::Result<u64, ()> {
        self.calls += 1;
        self.words.next().ok_or(())
    }
}
fn main() {
    if let Some(path) = std::env::args().nth(1) {
        let input = std::fs::read_to_string(path).unwrap();
        let words = input.split_whitespace().map(|s| s.parse().unwrap()).collect::<Vec<_>>();
        let mut rng = Cursor { words: words.into_iter(), calls: 0 };
        let plan = MaskedReplayPlan {
            width: 301, rows: 65536, trace_mask: 162, quotient_mask: 78, entropy_attempts: 5,
        };
        let b = ReplayEntropy::sample(plan, &mut rng).unwrap();
        println!("{} {} {} {}", b.trace.len(), b.quotient.len(), b.composition.len(), rng.calls);
        let show = |words: Vec<u64>| {
            println!("{}", words.iter().map(u64::to_string).collect::<Vec<_>>().join(" "));
        };
        show(rng.words.collect());
        let limbs = b.quotient.iter().chain(b.composition.iter()).flat_map(|x| x.coefficients);
        show(b.trace.iter().copied().chain(limbs).collect());
        return;
    }
    for line in std::io::stdin().lines() {
        let line = line.unwrap();
        let mut fields = line.split_whitespace();
        let name = fields.next().unwrap();
        let attempts = fields.next().unwrap().parse().unwrap();
        let words = fields.map(|s| s.parse().unwrap()).collect::<Vec<_>>();
        let mut rng = Cursor { words: words.into_iter(), calls: 0 };
        let result = match sample_base(&mut rng, attempts) {
            Ok(value) => value.to_string(),
            Err(Error::Draw("DEEP private entropy source failed")) => "failed".to_string(),
            Err(Error::Draw("DEEP private entropy rejection budget exhausted")) => "exhausted".to_string(),
            Err(Error::InvalidTraceShape { details }) => panic!("shape error: {details}"),
            Err(Error::Draw(other)) => panic!("unexpected sampler error: {other}"),
        };
        print!("{name} {result} {}", rng.calls);
        for x in rng.words { print!(" {x}"); }
        println!();
    }
}
"""


def harness() -> str:
    """Extract the actual draw loops, constructor, erasure and modulus declarations."""
    backend = BACKEND.read_text(encoding="utf-8")
    code = _source_code(backend)
    hit = _declaration(code, "const GOLDILOCKS_MODULUS: u64 =", None, str(BACKEND))
    modulus = backend[hit.start():code.index(";", hit.end()) + 1]
    replay = REPLAY.read_text(encoding="utf-8")
    helper = read_body(replay, _source_code(replay), "fn sample_base(", None, str(REPLAY))
    draw = read_body(replay, _source_code(replay), "fn sample(plan:", "ReplayEntropy", str(REPLAY))
    field = BACKEND.with_name("field.rs").read_text(encoding="utf-8")
    code = _source_code(field)
    hit = _declaration(code, "pub const GOLDILOCKS_MODULUS_V1: u64 =", None, "field.rs")
    prime = field[hit.start():code.index(";", hit.end()) + 1]
    ctor = read_body(field, code, "#[must_use] pub fn new(coefficients:", "GoldilocksFp4V1", "field.rs")
    erase = read_body(field, code, "impl zeroize::Zeroize for GoldilocksFp4V1", None, "field.rs")
    return (f"{HARNESS}\n{modulus}\n{prime}\n{erase}\nimpl GoldilocksFp4V1 {{ {ctor} }}\n"
            f"impl ReplayEntropy {{ {draw} }}\n{helper}\n")


def full_input() -> tuple[str, str]:
    """Reject four words at the first and last coordinate of each allocation."""
    p, top = 2**64 - 2**32 + 1, 2**64 - 1
    trace = 301 * 162
    first_composition = trace + 4 * 78
    count = first_composition + 4 * 131072
    edges = {0, trace - 1, trace, first_composition - 1, first_composition, count - 1}
    raw = []
    for i in range(count):
        if i in edges:
            raw.extend((p, top, p + 1, p + 2))
        raw.append(i)
    expected = f"{trace} 78 131072 {len(raw)}\n{top} 17\n" + " ".join(map(str, range(count))) + "\n"
    return " ".join(map(str, [*raw, top, 17])), expected


def cases():
    """Exercise each legal return and failure position, preserving unread words."""
    p, top = 2**64 - 2**32 + 1, 2**64 - 1
    rejected = [p, top, p + 1, top - 1, p]
    for i in range(5):
        for label, value in (("zero", 0), ("last", p - 1), ("middle", 37)):
            yield f"{label}-after-{i}", 5, rejected[:i] + [value, top, 19, 0]
        yield f"failure-after-{i}", 5, rejected[:i]
    yield "all-rejected", 5, rejected
    yield "forbidden-sixth", 5, rejected + [1, 2]
    yield "no-attempts", 0, [0, top]
    yield "one-attempt", 1, [p, 0]
    yield "six-attempts", 6, rejected + [1, 2]


def compare(names: list[str], rust: str, lean: str) -> None:
    """Require all labels, return values, call counts and unread suffixes."""
    left, right = rust.splitlines(), lean.splitlines()
    if not names or len(left) != len(names) or len(right) != len(names):
        raise ValueError("incomplete sampler replay")
    for name, a, b in zip(names, left, right, strict=True):
        if not a.startswith(name + " ") or a != b:
            raise ValueError(f"{name}: Rust {a!r}, Lean {b!r}")


def main() -> None:
    """Run an isolated Cargo package and Lean against the same finite streams."""
    with tempfile.TemporaryDirectory(prefix="fastpq-sampler-") as temp:
        work = Path(temp)
        source, request = work / "main.rs", work / "cases.txt"
        source.write_text(harness(), encoding="utf-8")
        shutil.copyfile(REPLAY.with_name("secret_polynomial.rs"), work / "secret_polynomial.rs")
        packages = tomllib.loads((ROOT / "Cargo.lock").read_text())["package"]
        version, = (pkg["version"] for pkg in packages if pkg["name"] == "zeroize")
        (work / "Cargo.toml").write_text(
            '[workspace]\n[package]\nname="sample"\nversion="0.0.0"\nedition="2024"\n'
            '[[bin]]\nname="sample"\npath="main.rs"\n[dependencies]\n'
            f'zeroize="={version}"\n', encoding="utf-8")
        names = []
        with request.open("w", encoding="ascii") as rows:
            for name, attempts, words in cases():
                print(name, attempts, *words, file=rows)
                names.append(name)
        subprocess.run(["cargo", "build", "--offline", "--quiet", "--manifest-path", str(work / "Cargo.toml"),
                        "--target-dir", str(work / "target")], check=True, cwd=ROOT)
        binary = work / "target/debug/sample"
        with request.open("rb") as data:
            rust = subprocess.run([str(binary)], stdin=data, text=True, stdout=subprocess.PIPE,
                                  check=True, cwd=ROOT)
        project = ROOT / "formal/lean"
        subprocess.run(["lake", "build", "Fastpq.Security.EntropyProgram"], cwd=project, check=True)
        lean = subprocess.run(
            ["lake", "env", "lean", "--run", "tools/FastpqSamplingReplay.lean", str(request)],
            cwd=project, check=True, text=True, stdout=subprocess.PIPE,
        )
        compare(names, rust.stdout, lean.stdout)
        print(f"Matched {len(names)} compiled sample_base cases, RNG calls and unread suffixes.")
        tape, expected = full_input()
        request.write_text(tape, encoding="ascii")
        for label, cmd in [
            ("Rust", [str(binary), str(request)]),
            ("Lean", ["lake", "env", "lean", "--run", "tools/FastpqSamplingReplay.lean",
                      "--full", str(request)]),
        ]:
            output = subprocess.check_output(cmd, text=True, cwd=project)
            if output != expected:
                raise ValueError(f"{label} disagrees on array lengths, cursor, suffix or mask coordinates")
        print("Matched all 573362 mask coordinates, 24 rejections and two unread words.")


if __name__ == "__main__":
    main()
