#!/usr/bin/env python3
"""Compare native AMX restore, pruning, handoffs and admission with Lean and independent bounds."""

from __future__ import annotations

from itertools import combinations, product
from pathlib import Path
import re
import subprocess
import tempfile

from isi_catalog import ROOT, rust_item

SOURCE = "crates/iroha_data_model/src/sumeragi_amx/participant.rs"
RETAINED = "crates/iroha_core/src/sumeragi/amx/native/retained.rs"
MAX_HEIGHT = 2**64 - 1
NO, OPEN, SETTLED = range(3)
PENDING = 4096
WINDOW = 7200

# Only the fields observed by the source predicates are needed. Keep height
# arithmetic in u64 so the checked and saturating operations execute in Rust.
TYPES = """
use std::io::{self, BufRead};
struct Range { first_height: u64, last_height: u64 }
struct ValidatorEpochContextV1 { authorization: Range }
struct Global { current: ValidatorEpochContextV1 }
enum AmxVoteV1 { No, Yes(()) }
struct AmxPreparedEntryV1 {
    tx: [u8; 32], begun_at: u64, deadline: u64, vote: AmxVoteV1, settled: Option<u64>,
}
type AmxParticipantStateV1 = Participant;
struct AmxTransferEscrowV1 { tx: [u8; 32], settled: Option<u64> }
fn identity(index: u64) -> [u8; 32] {
    let mut tx = [0; 32];
    tx[24..].copy_from_slice(&index.to_be_bytes());
    tx
}
struct Verified { height: u64 }
struct AmxDecisionV1 { tx: u64 }
struct AmxHeldDecisionV1 { decision: AmxDecisionV1, height: u64 }
enum AmxSettleOutcome { Held }
type AmxError = &'static str;
fn rejected(message: &'static str) -> AmxError { message }
struct Participant {
    global_height: u64, held: Vec<AmxHeldDecisionV1>,
    global: Global, prepared: Vec<AmxPreparedEntryV1>,
    decision_contexts: Vec<ValidatorEpochContextV1>,
}
fn context(first_height: u64, last_height: u64) -> ValidatorEpochContextV1 {
    ValidatorEpochContextV1 { authorization: Range { first_height, last_height } }
}
"""

# The handoff rows start after certificate verification. Supply only live source
# epochs. The opaque boundary validator has the same verdict as Crypto.successor.
HANDOFF = """
#[derive(Clone, Copy, PartialEq, Eq)]
struct Context { epoch: u64, authorization: Bounds, identity: u64 }
#[derive(Clone, Copy, PartialEq, Eq)]
struct Bounds { last_height: u64 }
struct Boundary { next: Context, valid: bool }
struct Schedule { boundary: Option<Boundary> }
struct ResultBody { schedule: Schedule }
struct Certified { epoch: u64, height: u64, certified_result: ResultBody }
struct Tracker { previous: Context, current: Context }
impl ResultBody {
    fn into_parts(self) -> ((), Self) { ((), self) }
}
fn need(ok: bool, message: AmxError) -> Result<(), AmxError> {
    if ok { Ok(()) } else { Err(message) }
}
fn proof_error(message: AmxError) -> AmxError { message }
impl Boundary {
    fn validate_against(&self, source: &Context) -> Result<(), AmxError> {
        need(self.valid && self.next.epoch == source.epoch + 1, "invalid boundary")
    }
}
impl Tracker {
    fn epoch(&self) -> u64 { self.current.epoch }
    fn context(&self, epoch: u64) -> Result<&Context, AmxError> {
        [&self.previous, &self.current].into_iter().find(|e| e.epoch == epoch).ok_or("epoch")
    }
    fn classify(&self, verified: Certified) -> Result<Option<Context>, AmxError> {
"""

DRIVER = """
fn main() {
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        if let Some(resident) = line.strip_prefix("resident ") {
            let mut words = resident.split_whitespace().map(|s| s.parse::<u64>().unwrap());
            let prior = words.next().unwrap();
            let incoming = words.next().unwrap();
            let global = Global { current: context(0, prior.max(incoming)) };
            let mut p = Participant {
                global, global_height: prior, prepared: vec![], held: vec![], decision_contexts: vec![]
            };
            let mut escrows = Vec::new();
            while let Some(deadline) = words.next() {
                let state = words.next().unwrap();
                let tx = identity(p.prepared.len() as u64 + 1);
                let settled = (state >= 2).then_some(state);
                let vote = if state == 0 { AmxVoteV1::No } else {
                    escrows.push(AmxTransferEscrowV1 { tx, settled });
                    AmxVoteV1::Yes(())
                };
                p.prepared.push(AmxPreparedEntryV1 {
                    tx, begun_at: deadline - 1, deadline, vote, settled,
                });
            }
            p.observe(incoming);
            escrows.retain(|record| retain_escrow(&p, record));
            let id = |tx: &[u8; 32]| u64::from_be_bytes(tx[24..].try_into().unwrap());
            print!("prepared");
            for e in p.prepared { print!(" {}", id(&e.tx)); }
            print!(" escrows");
            for s in escrows { print!(" {}/{}", id(&s.tx), s.settled.unwrap_or(1)); }
            println!();
            continue;
        }
        if let Some(handoff) = line.strip_prefix("handoff ") {
            let values: Vec<u64> = handoff.split_whitespace().map(|s| s.parse().unwrap()).collect();
            let [epoch, height, identity, valid] = values[..] else { panic!() };
            let context = |epoch, identity| Context {
                epoch, authorization: Bounds { last_height: 10 * (epoch + 1) }, identity,
            };
            let tracker = Tracker { previous: context(0, 1), current: context(1, 2) };
            let boundary = (identity != 0).then(|| Boundary {
                next: context(epoch + 1, identity), valid: valid == 1,
            });
            let result = tracker.classify(Certified {
                epoch, height, certified_result: ResultBody { schedule: Schedule { boundary } },
            });
            match result {
                Err(_) => println!("reject"),
                Ok(None) => println!("stale"),
                Ok(Some(next)) => println!("advance {}", next.identity),
            }
            continue;
        }
        if let Some(slots) = line.strip_prefix("slots ") {
            let values: Vec<u64> = slots.split_whitespace().map(|s| s.parse().unwrap()).collect();
            let [n, prior, incoming, deadline, at, state] = values[..] else { panic!() };
            let global = Global { current: context(0, prior) };
            let prepared = (0..n).map(|i| AmxPreparedEntryV1 {
                tx: identity(i), begun_at: deadline - 1, deadline,
                vote: if i == 0 && state == 0 { AmxVoteV1::No } else { AmxVoteV1::Yes(()) },
                settled: (i == 0 && state == 2).then_some(state),
            }).collect();
            let held = (0..n).map(|tx| AmxHeldDecisionV1 {
                decision: AmxDecisionV1 { tx }, height: if tx == 0 { at } else { prior },
            }).collect();
            let mut p = Participant {
                global, global_height: prior, prepared, held, decision_contexts: vec![]
            };
            let can_prepare = p.prepare_space(Verified { height: incoming }).is_ok();
            let can_hold = p.hold(AmxDecisionV1 { tx: n }, incoming).is_ok();
            println!("{} {}", can_prepare, can_hold);
            continue;
        }
        let mut words = line.split_whitespace().map(|s| s.parse::<u64>().unwrap());
        let start = words.next().unwrap();
        let tip = words.next().unwrap();
        let count = words.next().unwrap();
        let mut decision_contexts = Vec::new();
        for _ in 0..count {
            decision_contexts.push(context(words.next().unwrap(), words.next().unwrap()));
        }
        let mut prepared = Vec::new();
        while let Some(begun_at) = words.next() {
            let deadline = words.next().unwrap();
            let state = words.next().unwrap();
            let vote = if state == 0 { AmxVoteV1::No } else { AmxVoteV1::Yes(()) };
            let settled = (state == 2).then_some(state);
            let tx = identity(prepared.len() as u64);
            prepared.push(AmxPreparedEntryV1 { tx, begun_at, deadline, vote, settled });
        }
        let global = Global { current: context(start, tip) };
        let mut p = Participant {
            global, prepared, decision_contexts, global_height: tip, held: vec![]
        };
        print!("{}", p.covers_decision_intervals(start));
        p.prune_decision_contexts();
        for e in p.decision_contexts { print!(" {}", e.authorization.first_height); }
        println!();
    }
}
"""


def harness() -> str:
    """Compile native observation, escrow retention, Prepare, hold and history predicates."""
    def item(name):
        return rust_item(f"{SOURCE}::{name}")[2]

    helpers = "".join(item(name) for name in (
        "fn unresolved_yes(", "fn requires_context(", "fn decision_context_filter(",
        "fn fits_after_pruning<T>(",
    ))
    methods = item("fn covers_decision_intervals(") + item("pub fn prune_decision_contexts(")
    methods += item("fn hold(") + item("pub fn entry(") + item("fn observe(")
    retain = rust_item(f"{RETAINED}::fn retain_escrow(")[2]
    # Exercise the actual admission guard and its watermark without fabricating
    # a transaction, authorization, or host. The hold method can run unchanged.
    prepare = item("fn prepare<E: AmxEscrow>(")
    start = prepare.index("let global_height = ")
    watermark = prepare[start:prepare.index(";", start) + 1]
    guard = item("if !fits_after_pruning(&self.prepared")
    if guard not in prepare:
        raise ValueError("capacity check no longer belongs to Prepare")
    methods += ("fn prepare_space(&self, verified: Verified) -> Result<(), AmxError> {\n"
                + watermark + "\n" + guard + "Ok(())\n}\n")
    module = (ROOT / "crates/iroha_data_model/src/sumeragi_amx.rs").read_text(encoding="utf-8")
    constants = re.findall(r"^pub const MAX_AMX_(?:PENDING|DEADLINE_WINDOW): [^;]+;", module, re.M)
    if len(constants) != 2:
        raise ValueError("missing AMX table or window bound")
    handoff = rust_item("crates/iroha_data_model/src/sumeragi_amx/tracker.rs::fn verify_handoff(")[2]
    _, verified = handoff.split("let verified = self.verify_block(&proof.block)?;")
    return "\n".join([TYPES, *constants, helpers, "impl Participant {", methods, "}", retain,
                       HANDOFF, verified, "}", DRIVER])


def handoff_cases():
    """Both live epochs, early and final blocks, missing or conflicting successors."""
    for epoch, early, successor, valid in product(range(2), range(2), range(4), range(2)):
        identity = successor + epoch + 1 if successor else 0
        height = 10 * (epoch + 1) - early
        result = "reject"
        if not early and valid and identity:
            if epoch == 1:
                result = f"advance {identity}"
            elif identity == 2:
                result = "stale"
        yield f"handoff {epoch} {height} {identity} {valid}", result, "stale" if epoch == 0 else result


def cases():
    """Exercise every subset of uneven archive intervals at both ends of the height range."""
    for base in (0, MAX_HEIGHT - 15):
        ranges = [(base + first, base + last) for first, last in ((0, 0), (1, 3), (4, 5), (6, 9))]
        start = base + 10
        # One run ends below the largest representable deadline. The other
        # includes the last u64 height in the live suffix.
        for tip in (base + 12, base + 15):
            for mask in range(1 << len(ranges)):
                archive = [r for i, r in enumerate(ranges) if mask & (1 << i)]
                yield start, tip, archive, []
                for first, deadline in combinations(range(base, base + 16), 2):
                    yield start, tip, archive, [(first, deadline, OPEN)]
                # Reuse one witness across adjacent epochs, then switch to
                # another after a gap. Ignore settled obligations and No votes.
                yield start, tip, archive, [
                    (base, base + 2, OPEN), (base + 4, base + 8, SETTLED),
                    (base, tip, NO), (base + 7, base + 10, OPEN),
                ]
                yield start, tip, archive, [(base, tip, SETTLED), (base, tip, NO)]


def expected(start, tip, archive, entries):
    available = set(range(start, tip + 1))
    for first, last in archive:
        available.update(range(first, last + 1))
    required = set()
    covered = True
    for begin, deadline, state in entries:
        if state != OPEN:
            continue
        end = min(MAX_HEIGHT, deadline + 1)
        required.update(range(begin, end + 1))
        covered &= begin <= tip and all(h in available for h in range(begin, min(end, tip) + 1))
    kept = [str(first) for first, last in archive if any(h in required for h in range(first, last + 1))]
    return " ".join([str(covered).lower(), *kept])


def encode(start, tip, archive, entries):
    values = [start, tip, len(archive)]
    for row in archive + entries:
        values.extend(row)
    return " ".join(map(str, values))


def capacity_cases():
    """Only the first row can be reclaimed. Check both sources of the watermark."""
    for n in (0, PENDING - 1, PENDING, PENDING + 1):
        for watermark in (WINDOW + 10, MAX_HEIGHT):
            for prior, incoming in ((watermark, watermark - 1), (watermark - 1, watermark)):
                for offset in (-1, 0, 1):
                    deadline = min(watermark + offset, MAX_HEIGHT)
                    at = watermark - WINDOW + offset
                    for vote in (NO, OPEN, SETTLED):
                        prepare = n < PENDING or (n == PENDING and vote != OPEN and deadline < watermark)
                        hold = n < PENDING or (n == PENDING and at + WINDOW < watermark)
                        row = f"slots {n} {prior} {incoming} {deadline} {at} {vote}"
                        yield row, f"{prepare} {hold}".lower(), f"{n < PENDING} {n < PENDING}".lower()


def residence_cases():
    """No, open Yes, Abort and Commit on either side of the authenticated watermark."""
    for tip in (WINDOW + 10, MAX_HEIGHT - 1):
        for prior, incoming in ((tip, tip - 1), (tip - 1, tip)):
            for states in product(range(4), repeat=3):
                fields = ["resident", str(prior), str(incoming)]
                prepared, retained, original = [], [], []
                for tx, state in enumerate(states, start=1):
                    deadline = tip + tx - 2
                    fields.extend((str(deadline), str(state)))
                    live = deadline >= tip or state == OPEN
                    if live:
                        prepared.append(str(tx))
                    if state != NO:
                        original.append(f"{tx}/{state}")
                        if live:
                            retained.append(f"{tx}/{state}")
                prefix = ["prepared", *prepared, "escrows"]
                yield " ".join(fields), " ".join(prefix + retained), " ".join(prefix + original)


def main():
    lean = ROOT / "formal/lean"
    corpus = list(cases())
    rows = [encode(*case) for case in corpus]
    answers = [expected(*case) for case in corpus]
    slots, expected_slots, mutated_slots = zip(*capacity_cases())
    rows.extend(slots)
    answers.extend(expected_slots)
    handoffs, expected_handoffs, mutated_handoffs = zip(*handoff_cases())
    rows.extend(handoffs)
    answers.extend(expected_handoffs)
    residence, expected_residence, mutated_residence = zip(*residence_cases())
    rows.extend(residence)
    answers.extend(expected_residence)
    data = "\n".join(rows) + "\n"
    subprocess.run(["lake", "build", "Amx.DecisionCoverage", "Amx.DecisionContext",
                    "Amx.Settlement"], cwd=lean, check=True)
    with tempfile.TemporaryDirectory(prefix="amx-decision-") as directory:
        source = Path(directory) / "check.rs"
        binary = source.with_suffix("")
        source.write_text(harness(), encoding="utf-8")
        subprocess.run(["rustc", "--edition=2024", str(source), "-o", str(binary)], cwd=ROOT, check=True)
        for name, command in (
            ("Rust", [str(binary)]),
            ("Lean", ["lake", "env", "lean", "--run", "tools/AmxDecisionReplay.lean"]),
        ):
            output = subprocess.check_output(command, cwd=lean, text=True, input=data).splitlines()
            if len(output) != len(rows):
                raise ValueError(f"{name} emitted {len(output)} rows for {len(rows)} inputs")
            for row, want, got in zip(rows, answers, output, strict=True):
                if want != got:
                    raise ValueError(f"{name} decision replay {row}: expected {want!r}, got {got!r}")
        for rule, scope, inputs, normal, mutated in (
            ("DM61", "model", slots, expected_slots, mutated_slots),
            ("DM62", "model", handoffs, expected_handoffs, mutated_handoffs),
            ("HC1064", "core", residence, expected_residence, mutated_residence),
        ):
            subprocess.run(["rustc", "--edition=2024", "--cfg", "test", "--cfg",
                            f'sumeragi_{scope}_mutation="{rule}"', str(source), "-o", str(binary)],
                           cwd=ROOT, check=True)
            mutant = subprocess.check_output([binary], input="\n".join(inputs) + "\n", text=True).splitlines()
            if tuple(mutant) != mutated or mutated == normal:
                raise ValueError(f"{rule} did not reproduce its expected regression")
    print(f"Rust and Lean matched coverage and retained epochs on {len(corpus)} AMX histories.")
    print(f"Matched Prepare and hold on {len(slots)} capacity cases and detected DM61.")
    print(f"Matched {len(handoffs)} certified handoff cases and detected DM62.")
    print(f"Matched {len(residence)} resident escrow cases and detected HC1064.")


if __name__ == "__main__":
    main()
