#!/usr/bin/env python3
"""Compare the quantity limb loops and empty Vec reservations with Lean.

Run after building Fastpq. Extract the actual checked quantity methods,
including the decimal range check. Select operands whose possible sums
and nonnegative differences have a legal common scale. This isolates the
limb projection from the separate ledger normalization obligation.
The effect replay uses the original check_effect_arithmetic body with
minimal typed inputs for asset identity and the zero-amount test.
"""
from pathlib import Path
import subprocess
import tempfile

from isi_catalog import ROOT, rust_item

SOURCE = "crates/iroha_data_model/src/fastpq/quantity_units.rs"
EFFECT = "crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs"
STRIDES = (0, 1, 2, 32, 1024, 1025, 2416)
COUNTS = (0, 1, 2, 3, 4, 8, 77)


def vectors():
    """Cross word boundaries, long carries and borrows, and the highest used limb."""
    for scale in (0, 28):
        unit = 10**scale
        for left, right in [(0, 0), (0, 1), (1, 0), (1, 1), (2**511 - 1, 0)]:
            yield left * unit, right * unit, scale
        for bits in [*range(32, 511, 32), 510]:
            for left, right in [(2**bits - 1, 1), (2**bits, 1), (1, 2**bits)]:
                yield left * unit, right * unit, scale


def limbs(value):
    """Split an exact nonnegative integer without truncating it."""
    if not 0 <= value < 2**608:
        raise ValueError("expected a 19-limb value")
    return [(value >> (32 * i)) & 0xFFFFFFFF for i in range(19)]


def effects():
    """Each row gives the amount, four port values and the expected decision."""
    for kind, data in (
        ("transfer", (3, 8, 5, 2, 5)),
        ("transfer", (1, 2**32, 2**32 - 1, 2**32 - 1, 2**32)),
        ("mint", (3, 8, 11, 14, 17)),
        ("burn", (3, 8, 5, 14, 11)),
        ("retire", (0, 0, 0, 1, 0)),
    ):
        yield kind, data, True
        for i in range(1, 5):
            changed = list(data)
            changed[i] += 1
            yield kind, tuple(changed), False
    yield "mint", (0, 1, 1, 2, 2), False
    yield "mint", (1, 2, 3, 1, 2), False
    yield "burn", (1, 2, 1, 1, 0), False
    yield "transfer", (2, 1, 0, 2, 4), False
    yield "burn", (0, 1, 1, 2, 2), True


def rust_source():
    """Keep the method bodies intact, using only std and the production constants."""
    sections = [
        "//! FASTPQ storage replay.",
        "use core::cmp::Ordering;",
        rust_item("crates/iroha_primitives/src/numeric.rs::pub const MAX_DECIMAL_SCALE:")[2],
        rust_item(f"{SOURCE}::pub const FASTPQ_QUANTITY_UNIT_LIMBS:")[2],
        "#[derive(Clone, Copy, PartialEq, Eq)]",
        rust_item(f"{SOURCE}::pub struct FastpqQuantityUnits {{")[2],
        "impl FastpqQuantityUnits {",
    ]
    sections.extend(rust_item(f"{SOURCE}::pub fn {name}(")[2]
                    for name in ("from_limbs", "checked_cmp", "checked_add", "checked_sub"))
    sections.extend(rust_item(f"{SOURCE}::pub const fn {name}(")[2] for name in ("scale", "limbs"))
    sections.append("}")
    sections.extend(rust_item(f"{SOURCE}::fn {name}(")[2]
                    for name in ("canonical_magnitude_fits", "divide_by_ten", "split_wide_limb"))
    sections.extend([r"""
struct Key { asset: u32 }
struct Transfer { source: Key, destination: Key }
struct Amount(u64);
impl Amount { fn is_zero(&self) -> bool { self.0 == 0 } }
struct Change { amount: Amount }
enum FastpqExecutionEffectKindV1 { Transfer(Transfer), Mint(Change), Burn(Change), Retire(()) }
enum FastpqOperationKind { Transfer, Mint, Burn, MetaSet }
type Result<T> = std::result::Result<T, &'static str>;
fn invariant(s: &'static str) -> &'static str { s }
""", rust_item(f"{EFFECT}::fn check_effect_arithmetic(")[2]])
    sections.append(r"""
fn unit(n: u64) -> FastpqQuantityUnits {
    let mut digits = [0; 19];
    digits[0] = n as u32;
    digits[1] = (n >> 32) as u32;
    FastpqQuantityUnits::from_limbs(digits, 0).unwrap()
}
fn effect(kind: &str, [q, a, b, c, d]: [u64; 5]) {
    use FastpqExecutionEffectKindV1 as K;
    let change = Change { amount: Amount(q) };
    let operation = match kind {
        "transfer" => K::Transfer(Transfer { source: Key { asset: 7 }, destination: Key { asset: 7 } }),
        "mint" => K::Mint(change),
        "burn" => K::Burn(change),
        "retire" => K::Retire(()),
        _ => unreachable!(),
    };
    let ports = [a, b, c, d].map(unit);
    println!("{}", check_effect_arithmetic(&operation, unit(q), &ports).is_ok());
}
fn show(x: Option<FastpqQuantityUnits>) -> String {
    x.map_or_else(|| "-".into(), |u| u.limbs.map(|d| d.to_string()).join(","))
}
fn pair(x: [u32; 19], y: [u32; 19], scale: u32) {
    let a = FastpqQuantityUnits::from_limbs(x, scale).unwrap();
    let b = FastpqQuantityUnits::from_limbs(y, scale).unwrap();
    println!("{} {} {}", a.checked_cmp(&b).unwrap() != Ordering::Greater,
        show(a.checked_add(&b)), show(a.checked_sub(&b)));
}
fn reserve<const N: usize>(count: usize) {
    let mut v = Vec::<[u8; N]>::new();
    v.try_reserve(count).unwrap();
    println!("{} {} {}", N, count, v.capacity());
}
fn main() {
    assert_eq!(usize::BITS, 64);
""")
    sections.extend(f"pair({limbs(x)}, {limbs(y)}, {scale});" for x, y, scale in vectors())
    sections.extend(f"reserve::<{size}>({n});" for size in STRIDES for n in COUNTS)
    sections.extend(f'effect("{kind}", {list(data)});' for kind, data, _ in effects())
    return "\n".join([*sections, "}"])


def lean_source():
    """Call the executable definitions used in the proofs."""
    lines = ["""import Fastpq.Security.RuntimeVec
import Fastpq.Security.EffectExecution
open Fastpq.Security.QuantityWords
def unit (n : Nat) : Units :=
  ⟨[Fin.ofNat _ n,Fin.ofNat _ (n / 4294967296)] ++ List.replicate 17 0, by simp, 0⟩
def effect (kind : Fastpq.Effects.Kind) (q a b c d : Nat) : IO Unit :=
  IO.println (Fastpq.Security.EffectExecution.check
    ⟨7,kind,unit q,⟨0,unit a,unit b⟩,⟨1,unit c,unit d⟩⟩)
def showLimbs : Option (List Digit) → String
  | none => "-"
  | some xs => String.intercalate "," (xs.map (fun d => toString d.val))
def pair (x y : List Digit) : IO Unit := do
  let add := showLimbs (run plus x y false)
  let sub := showLimbs (run minus x y false)
  IO.println s!"{ordered x y} {add} {sub}"
def reserve (stride n : Nat) : IO Unit := do
  IO.println s!"{stride} {n} {Fastpq.Security.Runtime.Vec.capacity n stride}"
set_option maxRecDepth 8192
set_option maxHeartbeats 4000000
def main : IO Unit := do"""]
    lines.extend(f"  pair {limbs(x)} {limbs(y)}" for x, y, _ in vectors())
    lines.extend(f"  reserve {size} {n}" for size in STRIDES for n in COUNTS)
    lines.extend(f"  effect .{kind} " + " ".join(map(str, data)) for kind, data, _ in effects())
    return "\n".join(lines)


def compare(actual, model):
    """Reject missing rows, equal shifts of both streams and any wrong digit."""
    expected = []
    for x, y, _ in vectors():
        total = ",".join(map(str, limbs(x + y)))
        diff = "-" if x < y else ",".join(map(str, limbs(x - y)))
        expected.append(f"{str(x <= y).lower()} {total} {diff}")
    for size in STRIDES:
        for n in COUNTS:
            minimum = 8 if size == 1 else 4 if size <= 1024 else 1
            slots = 2**64 - 1 if size == 0 else max(minimum, n) if n else 0
            expected.append(f"{size} {n} {slots}")
    expected.extend(str(ok).lower() for _, _, ok in effects())
    for i, (a, b, want) in enumerate(zip(actual, model, expected, strict=True)):
        if a != b or a != want:
            raise ValueError(f"storage replay differs at row {i}: Rust {a}, Lean {b}, expected {want}")


def main():
    """Build both programs in a private directory and compare every result."""
    with tempfile.TemporaryDirectory(prefix="fastpq-storage-") as tmp:
        folder = Path(tmp)
        rust, lean, binary = folder / "storage.rs", folder / "Storage.lean", folder / "storage"
        rust.write_text(rust_source(), encoding="utf-8")
        lean.write_text(lean_source(), encoding="utf-8")
        subprocess.run(["rustc", "--edition=2024", rust, "-o", binary], cwd=ROOT, check=True)
        actual = subprocess.check_output([binary], text=True).splitlines()
        model = subprocess.check_output(["lake", "env", "lean", "--run", lean],
                                        cwd=ROOT / "formal/lean", text=True).splitlines()
        compare(actual, model)
        print(f"Matched {len(list(vectors()))} checked quantity pairs, "
              f"{len(STRIDES) * len(COUNTS)} empty Vec reservations and "
              f"{len(list(effects()))} ledger arithmetic cases.")


if __name__ == "__main__":
    main()
