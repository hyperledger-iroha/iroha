#!/usr/bin/env python3
"""Translate the accepting q77 verifier schedule and check its Lean definition.

The translation is a recognized source subset, with Rust token trees checked
by rustc. It projects failures to rejection, treats digest and whole-tape
labels as ideal oracle responses, and leaves the implementations of plans,
geometry, OOD, Merkle authentication and chain checking as explicit owners.
The checked routines use typed, decoded frames and successful allocation.
"""

import argparse
from pathlib import Path
import re
from string import Template

from sumeragi_rust_source import _declaration, _source_code, match_rust_tokens, read_body

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "crates/fastpq_prover/src/backend"
LEAN = ROOT / "formal/lean/Fastpq/Security/VerifierSchedule.lean"
ENGINE = "deep_engine.rs"
BINDING = "deep_binding.rs"
GEOMETRY = "deep_geometry.rs"
BEGIN = "-- Begin translated verifier.\n"
END = "-- End translated verifier."

# These closed token patterns fix the control flow. The generator extracts
# the message dimensions, commitment labels, expected phases and root indices.
FUNCTIONS = {
    "verify": (ENGINE, "fn verify_bound(", None, """fn verify_bound(
    relation: &impl DeepRelation,
    decoded: &DecodedProof,
    proof_bytes: usize,
    binding: &Context,
) -> Result<VerifiedDeepProof> {
    let proof = decoded.proof();
    let mut transcript = Transcript::new(binding.clone());
    if transcript.challenge().map_err(binding_error)? != Message::Dummy {
        return Err(shape(
            "DEEP transcript must start with its complete dummy message",
        ));
    }
    transcript
        .commit_root(Oracle::$first, proof.row_root.as_fastpq())
        .map_err(binding_error)?;
    let alphas = fields(&mut transcript, CONSTRAINTS)?;
    transcript
        .commit_root(Oracle::$second, proof.quotient_root.as_fastpq())
        .map_err(binding_error)?;
    let z = fields(&mut transcript, 1)?[0];
    transcript
        .commit_ood(&proof.ood.current, &proof.ood.next, &proof.ood.quotient)
        .map_err(binding_error)?;
    let lambda = fields(&mut transcript, 1)?[0];
    let mut betas = [F::ZERO; $folds];
    for (round, beta) in (0_u8..).zip(betas.iter_mut()) {
        transcript
            .commit_root(
                Oracle::Fri(round),
                proof.fri_roots[usize::from(round)].as_fastpq(),
            )
            .map_err(binding_error)?;
        *beta = fields(&mut transcript, 1)?[0];
    }
    transcript
        .commit_root(Oracle::Terminal, proof.fri_roots[$terminal].as_fastpq())
        .map_err(binding_error)?;
    let Message::Queries(queries) = transcript.challenge().map_err(binding_error)? else {
        return Err(shape(
            "DEEP final transcript message must contain complete queries",
        ));
    };
    let plans = decoded.plans_for(&queries)?;
    let geometry = DeepGeometry::new()?;
    let composition = geometry.check_ood(
        relation.deep_relation(),
        &alphas,
        z,
        &proof.ood.current,
        &proof.ood.next,
        &proof.ood.quotient,
    )?;
    let (initial_leaves, initial_parents) = authenticate(binding, proof, plans)?;
    let (fold_checks, fri_leaves, fri_parents) = check_chains(
        &geometry,
        &composition,
        lambda,
        &betas,
        plans.initial.queried_indices(),
        proof,
        binding,
        plans,
    )?;
    let leaf_hashes = initial_leaves + fri_leaves;
    let parent_hashes = initial_parents + fri_parents;
    let work = VerificationWork {
        proof_bytes,
        air_evaluations: 1,
        leaf_hashes,
        parent_hashes,
        h_calls: leaf_hashes + parent_hashes + 9 + 1,
        verifier_messages: 10,
        g_tape_bytes: 30_920,
        fold_checks,
        terminal_values: proof.terminal.len(),
    };
    Ok(VerifiedDeepProof {
        row_root: proof.row_root,
        work,
    })
}"""),
    "fields": (ENGINE, "fn fields(transcript:", None, """fn fields(transcript: &mut Transcript, expected: usize) -> Result<Vec<F>> {
    match transcript.challenge().map_err(binding_error)? {
        Message::Fields(values) if values.len() == expected => Ok(values),
        _ => Err(shape("DEEP transcript field message has another dimension")),
    }
}"""),
    "round": (BINDING, "pub(super) fn new(ordinal:", 'Round', """pub(super) fn new(ordinal: u8) -> Result<Self> {
    (1..=10)
        .contains(&ordinal)
        .then_some(Self(ordinal))
        .ok_or(BindingError::Round)
}"""),
    "size": (BINDING, "pub(super) const fn tape_bytes(", 'Round', """pub(super) const fn tape_bytes(self) -> usize {
    match RawTapeRoundV1::new(self.0) {
        Some(round) => round.tape_bytes(),
        None => unreachable!(),
    }
}"""),
    "decode": (BINDING, "fn decode_tape(", None, """fn decode_tape(tape: &RawTapeV1) -> Result<Message> {
    let decoded = tape.decode().map_err(|error| match error {
        RawTapeErrorV1::BaseOod => BindingError::BaseOod,
        RawTapeErrorV1::Exhausted => BindingError::Exhausted,
        RawTapeErrorV1::Allocation | RawTapeErrorV1::Length => BindingError::Tape,
    })?;
    Ok(match decoded {
        RawTapeMessageV1::Dummy => Message::Dummy,
        RawTapeMessageV1::Queries(queries) => Message::Queries(queries),
        RawTapeMessageV1::Fields(values) => Message::Fields(
            values
                .into_iter()
                .map(|v| F::new(v).expect("finite decoder returns canonical limbs"))
                .collect(),
        ),
    })
}"""),
    "init": (BINDING, "pub(super) fn new(context:", 'Transcript', """pub(super) fn new(context: Context) -> Self {
    Self {
        context,
        predecessor: Digest::default(),
        phase: Phase::Ready(Round(1)),
    }
}"""),
    "challenge": (BINDING, "pub(super) fn challenge(", 'Transcript', """pub(super) fn challenge(&mut self) -> Result<Message> {
    self.challenge_owned(|context, round, body| {
        Ok(context.framing.tape(
            RawTapeRoundV1::new(round.0).ok_or(BindingError::Round)?,
            body,
        )?)
    })
}"""),
    "owned": (BINDING, "fn challenge_owned(", 'Transcript', """fn challenge_owned(
    &mut self,
    derive: impl FnOnce(&Context, Round, &[u8]) -> Result<RawTapeV1>,
) -> Result<Message> {
    let Phase::Ready(round) = self.phase else {
        self.phase = Phase::Aborted;
        return Err(BindingError::Phase);
    };
    self.phase = Phase::Aborted;
    let predecessor = self.predecessor.into_bytes();
    let frame = self.context.framing.frame(
        4,
        0,
        round.0,
        0,
        0,
        round.tape_bytes(),
        BodyFields::One(&predecessor),
    );
    let encoded = super::compact_sha3::encode_private_frame(&frame)?;
    let raw = derive(&self.context, round, &encoded)?;
    if raw.round().ordinal() != round.0 {
        return Err(BindingError::Phase);
    }
    let message = decode_tape(&raw)?;
    self.phase = if round.0 == 10 {
        Phase::Complete
    } else {
        Phase::Pending { round, raw }
    };
    Ok(message)
}"""),
    "commit": (BINDING, "pub(super) fn commit_root(", 'Transcript', """pub(super) fn commit_root(&mut self, oracle: Oracle, root: Digest) -> Result<()> {
    let Phase::Pending { round, .. } = &self.phase else {
        self.phase = Phase::Aborted;
        return Err(BindingError::Phase);
    };
    let expected = match round.0 {
        $row => Oracle::Row,
        $quotient => Oracle::QuotientAndMask,
        $start..=$stop => Oracle::Fri(round.0 - $delta),
        $last => Oracle::Terminal,
        _ => {
            self.phase = Phase::Aborted;
            return Err(BindingError::Phase);
        }
    };
    if oracle != expected {
        self.phase = Phase::Aborted;
        return Err(BindingError::Phase);
    }
    self.commit_digest(root)
}"""),
    "ood": (BINDING, "pub(super) fn commit_ood(", 'Transcript', """pub(super) fn commit_ood(&mut self, current: &[F], next: &[F], quotient: &[F]) -> Result<()> {
    if !matches!(
        self.phase,
        Phase::Pending {
            round: Round($answer),
            ..
        }
    ) {
        self.phase = Phase::Aborted;
        return Err(BindingError::Phase);
    }
    let digest = match self.context.hash_ood(current, next, quotient) {
        Ok(digest) => digest,
        Err(error) => {
            self.phase = Phase::Aborted;
            return Err(error);
        }
    };
    self.commit_digest(digest)
}"""),
    "digest": (BINDING, "fn commit_digest(", 'Transcript', """fn commit_digest(&mut self, root: Digest) -> Result<()> {
    let Phase::Pending { round, raw } = std::mem::replace(&mut self.phase, Phase::Aborted)
    else {
        return Err(BindingError::Phase);
    };
    self.predecessor = self.context.chain(round, raw.as_bytes(), root)?;
    self.phase = Phase::Ready(Round::new(round.0 + 1)?);
    Ok(())
}"""),
    "chain": (BINDING, "fn chain(", 'Context', """fn chain(&self, round: Round, tape: &[u8], root: Digest) -> Result<Digest> {
    if round.0 == 10 || tape.len() != round.tape_bytes() {
        return Err(BindingError::Phase);
    }
    Ok(self.framing.hash_frame(&self.framing.frame(
        3,
        0,
        round.0,
        0,
        0,
        Digest::BYTES,
        BodyFields::Two(tape, &root.into_bytes()),
    ))?)
}"""),
    "hash": (BINDING, "fn hash_ood(", 'Context', """fn hash_ood(&self, current: &[F], next: &[F], quotient: &[F]) -> Result<Digest> {
    let bytes = ood_bytes(current, next, quotient)?;
    Ok(self.framing.hash_frame(&self.framing.frame(
        1,
        $oodtag,
        0,
        0,
        0,
        Digest::BYTES,
        BodyFields::One(&bytes),
    ))?)
}"""),
}

RULES = Template("""def program : List Step :=
  [(0,.$first),($constraints,.$second),(1,.ood)] ++
  ((List.range $folds).map (fun j => (1,.fri j))) ++ [(1,.terminal)]

def expected (i : Nat) : Option Target :=
  if i = $row then some .row else if i = $quotient then some .quotient
  else if i = $answer then some .ood
  else if $start ≤ i ∧ i ≤ $stop then some (.fri (i-$delta))
  else if i = $last then some .terminal else none

def root (d : Table) (ctx : Nat) (p : Proof) : Target → Option Nat
  | .row => some p.row
  | .quotient => some p.quotient
  | .ood => lookup d (.leaf ctx $oodtag p.oodPayload)
  | .fri j => some (p.fri j)
  | .terminal => some (p.fri $terminal)

def advance (ctx : Nat) (d : Table) (p : Proof) (s : Cursor) (step : Step) :
    Option Cursor := do
  let i := s.links.length + 1
  let y ← lookup d (draw ctx s.links)
  let vals ← unpack step.1 (run i (materialize i y))
  if expected i ≠ some step.2 then none else
    let r ← root d ctx p step.2
    let digest ← lookup d (.chain ctx i y r)
    return ⟨⟨y,r,digest⟩ :: s.links,vals :: s.responses⟩

def gate (o : Owners) (rs : List Vector) (qs : List Nat) : Bool :=
  match rs.reverse with
  | [[],alpha,[z],[lam],[b0],[b1],[b2],[b3],[b4]] =>
    o.plans qs && o.geometry && o.ood alpha z && o.authenticate &&
      o.chains alpha z lam [b0,b1,b2,b3,b4] qs
  | _ => false

def finish (s : Cursor) (y : Nat) (o : Owners) : Result → Option Receipt
  | .queries qs => if gate o s.responses qs then some ⟨s,y,qs⟩ else none
  | _ => none

def verify (ctx : Nat) (d : Table) (p : Proof) (o : Owners) : Option Receipt := do
  let s ← program.foldlM (advance ctx d p) (Cursor.mk [] [])
  let y ← lookup d (draw ctx s.links)
  finish s y o (run 10 (materialize 10 y))
""")

TARGETS = {"Row": "row", "QuotientAndMask": "quotient", "Terminal": "terminal"}


def sources() -> dict[str, str]:
    """Load the verifier, challenge owner and field dimension declaration."""
    return {path: (SRC / path).read_text(encoding="utf-8") for path in (ENGINE, BINDING, GEOMETRY)}


def translate(files: dict[str, str]) -> str:
    """Specialize the finite schedule for these sources, failing on unsupported syntax."""
    actual, patterns, values = {}, {}, {}
    code = {path: _source_code(source) for path, source in files.items()}
    assignment = "pub(super) const CONSTRAINTS: usize ="
    start = _declaration(code[GEOMETRY], assignment, None, GEOMETRY).start()
    end = code[GEOMETRY].index(";", start) + 1
    actual["dimension"] = files[GEOMETRY][start:end]
    tokens = code[GEOMETRY][start:end].split("=", 1)[1].rstrip(";").strip()
    if not re.fullmatch(r"[1-9][0-9]{0,4}", tokens):
        raise ValueError("invalid verified coefficient count")
    values["constraints"] = tokens
    patterns["dimension"] = f"{assignment} {tokens};"
    for name, (path, tag, owner, pattern) in FUNCTIONS.items():
        source = read_body(files[path], code[path], tag, owner, path)
        # First extract the numbered slots and loop bounds; rustc then checks
        # all tokens including the fixed names, literals and joint operators.
        chunks = re.split(r"\$([a-z]+)", _source_code(pattern))
        grammar = []
        for i, token in enumerate(chunks):
            if not i % 2:
                grammar.append(re.escape(re.sub(r"\s+", "", token)))
            elif token in ("first", "second"):
                grammar.append(f"(?P<{token}>{'|'.join(TARGETS)})")
            else:
                grammar.append(f"(?P<{token}>0|[1-9][0-9]?)")
        m = re.fullmatch("".join(grammar), re.sub(r"\s+", "", _source_code(source)))
        if not m:
            raise ValueError(f"unsupported verifier rule in {name}")
        for key, val in m.groupdict().items():
            values[key] = TARGETS.get(val, val)
        actual[name] = source
        patterns[name] = Template(pattern).substitute(m.groupdict())
    match_rust_tokens(actual, patterns, ROOT)
    # These owners have fixed-size arrays and a separate answer phase. A
    # change to their control flow requires an updated translation.
    if values["folds"] != "5" or values["terminal"] != "5" or values["answer"] != "3":
        raise ValueError("unsupported verifier dimensions or answer phase")
    if [values[k] for k in ("row", "quotient", "start", "stop", "delta", "last")] != [
            "1", "2", "4", "8", "4", "9"]:
        raise ValueError("unsupported commit_root schedule")
    return RULES.substitute(values)


def check(files: dict[str, str], lean: str) -> None:
    """Check the translated program together with its proof-side projection."""
    if lean.count(BEGIN) != 1 or lean.count(END) != 1:
        raise ValueError("missing or duplicated schedule")
    if lean.split(BEGIN)[1].split(END)[0] != translate(files):
        raise ValueError("Rust schedule differs from VerifierSchedule.lean")


def main() -> None:
    """Check the source translation or print the specialized program."""
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--print", action="store_true")
    args = parser.parse_args()
    try:
        if args.print:
            print(translate(sources()), end="")
        else:
            check(sources(), LEAN.read_text(encoding="utf-8"))
            print("Matched verify_bound, fields and 11 transcript owner routines.")
    except ValueError as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
