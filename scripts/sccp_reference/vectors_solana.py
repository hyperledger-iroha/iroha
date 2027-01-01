"""Vectors of the Solana destination (`fixtures/sccp/solana_v1.json`, `specs/sccp.md` §5.6).

The Rust program in `contracts/solana/sccp` replays every row: the hash to the
curve with its hints, the addresses, the payloads and the state machine.
"""

from __future__ import annotations

import dataclasses

from .common import MAX_FAST_PAUSE_MS, be32, be64, hx, rep, sha256
from .destination import Deployment, solana_record
from .finality import FLAG_ACTIVE, FinalityHeader
from .hash_to_curve import hash_to_g2
from .keccak import keccak256
from .merkle import transfer_leaf
from .payload import SOLANA, TAIRA, Payload, encode_payload, message_id
from .scenario import CertificatePool, Scenario
from .solana_hash import encode_fp2, hints
from .taira import Committee, TairaSim

SECOND, MINUTE, HOUR, DAY = 1_000, 60_000, 3_600_000, 86_400_000
T0 = 1_790_000_000_000
NETWORK_ID = rep(0xA1)
INSTANCE = rep(0x77)
GENERATION, START, VALIDITY = 5, 1000, 14 * DAY
REVISION = 1
CAP = 10 * 10**9
PROGRAM = sha256(b"sccp solana test program")
RECIPIENT = sha256(b"sccp solana test wallet")
TAIRA_ACCOUNT = b"taira-account-bytes"

_Q = 2**255 - 19
_D = -121665 * pow(121666, -1, _Q) % _Q


def _is_ed25519_point(data: bytes) -> bool:
    """Whether 32 bytes decompress to a point of edwards25519; a program address must not."""
    y = int.from_bytes(data, "little") & ((1 << 255) - 1)
    x2 = (y * y - 1) * pow(_D * y * y + 1, -1, _Q) % _Q
    return x2 == 0 or pow(x2, (_Q - 1) // 2, _Q) == 1


def program_address(seeds: list[bytes], program: bytes) -> tuple[bytes, int]:
    """`Pubkey::find_program_address`."""
    for bump in range(255, -1, -1):
        address = sha256(*seeds, bytes([bump]), program, b"ProgramDerivedAddress")
        if not _is_ed25519_point(address):
            return address, bump
    raise AssertionError("no bump seed")


def committee(first: int, n: int = 4) -> Committee:
    return Committee(f"K{first}_{n}", tuple(range(first, first + n)))


def params(root: bytes, until_ms: int) -> bytes:
    """The 132 deployment parameters."""
    return b"".join(
        [NETWORK_ID, INSTANCE, be32(REVISION), be64(CAP), be64(GENERATION), root, be64(START), be64(until_ms)]
    )


def route_address(encoded: bytes) -> tuple[bytes, int]:
    return program_address([b"route", keccak256(b"SCCP/SOLANA/ROUTE/V1", encoded)], PROGRAM)


class _Env:
    """A route with generation 5 pinned at height 1000 and the Taira network it follows."""

    def __init__(self, pool: CertificatePool, first: Committee | None = None):
        self.pool = pool
        self.first = first or committee(40)
        self.until = T0 + VALIDITY
        self.word, _ = route_address(params(self.first.root, self.until))
        self.sim = TairaSim(NETWORK_ID, INSTANCE, SOLANA, self.word)
        self.sim.start(GENERATION, self.first, START, T0, VALIDITY)

    def scenario(self, name: str, description: str) -> Scenario:
        deployment = Deployment(
            flavor="solana",
            taira_network_id=NETWORK_ID,
            consensus_instance=INSTANCE,
            network=SOLANA,
            destination_word=self.word,
            route_revision=REVISION,
            max_wrapped_supply=CAP,
            pin_generation=GENERATION,
            pin_root=self.first.root,
            pin_start_height=START,
            pin_until_ms=self.until,
            pin_keys=self.first.keys,
        )
        return Scenario(name, description, deployment, self.pool)

    def block(self, height: int, ts: int, leaves=None, **fields):
        return self.sim.block(height, ts, leaves, **fields)

    def transfer(self, nonce: int, amount: int, deadline_ms: int, recipient: bytes = RECIPIENT):
        return self.sim.transfer(nonce, amount, deadline_ms, recipient)

    def cert(self, block, signer: Committee | None = None, label: str | None = None, next_committee=None, **fields):
        header = getattr(block, "header", block)
        signer = signer or block.generation.committee
        return (self.sim.certify(header, signer, **fields), label or f"X_{header.height}", signer.name, next_committee)

    def forged(self, height: int, ts: int, signer: Committee, **fields):
        fields = {"generation": GENERATION, "flags": FLAG_ACTIVE, "committee_root": signer.root, **fields}
        header = FinalityHeader(network_id=NETWORK_ID, height=height, timestamp_ms=ts, **fields)
        return self.cert(header, signer, label=f"forged_X_{height}")


def _changed(entry: tuple, label: str, **fields) -> tuple:
    cert, _, signer, following = entry
    # The pool tells certificates apart by their EVM form, which this destination never reads.
    fields.setdefault("signature_evm", label.encode().ljust(192, b"\0"))
    return (dataclasses.replace(cert, **fields), label, signer, following)


def scenarios(pool: CertificatePool) -> tuple[list[Scenario], dict[str, Committee]]:
    out: list[Scenario] = []
    committees = {c.name: c for c in (committee(40), committee(44), committee(48), committee(60, 7), committee(70, 31))}
    k0, k1, k2, seven, most = committees.values()

    env = _Env(pool)
    sim = env.sim
    first = env.block(1010, T0 + 10 * SECOND, [env.transfer(0, 10**9, T0 + DAY), env.transfer(1, 2 * 10**9, T0 + HOUR)])
    second = env.block(
        1020,
        T0 + 20 * SECOND,
        [
            sim.control(1, 1, 1, 0, rep(0xC1), rep(0xE1)),
            env.transfer(2, CAP, T0 + DAY),
            env.transfer(4, 1, T0 + DAY, env.word),
            env.transfer(4096, 5, T0 + DAY),
        ],
    )
    sc = env.scenario(
        "transfers",
        "a certificate stores a checkpoint; transfers of its block and of an earlier block mint once; the deadline, "
        "the recipient, the supply cap, the proof and the consumed set are checked",
    )
    now = T0 + MINUTE
    stored = ("checkpoint", second.x)
    sc.finalize(stored, sim.message_proof(1010, 0, second.header), now, "UnknownCheckpoint")
    sc.submit([env.cert(second)], now, "ok")
    sc.submit([env.cert(second)], now, "NothingToDo")
    sc.finalize(stored, sim.message_proof(1010, 0, second.header), now, "ok")
    sc.finalize(stored, sim.message_proof(1010, 0, second.header), now, "AlreadyConsumed")
    sc.finalize(stored, sim.message_proof(1020, 1, second.header), now, "SupplyCapExceeded")
    sc.finalize(stored, sim.message_proof(1020, 2, second.header), now, "BadRecipient")
    sc.finalize(stored, sim.message_proof(1020, 3, second.header), now, "ok")
    good = sim.message_proof(1010, 1, second.header)
    sc.finalize(stored, dataclasses.replace(good, leaf_index=0), now, "BadProof")
    sc.finalize(stored, dataclasses.replace(good, path=[]), now, "BadProof")
    sc.finalize(stored, dataclasses.replace(good, path=good.path + [rep(1)]), now, "BadProof")
    sc.finalize(
        stored, dataclasses.replace(good, block=dataclasses.replace(good.block, history_index=1)), now, "BadProof"
    )
    sc.finalize(
        stored, dataclasses.replace(good, block=dataclasses.replace(good.block, message_count=3)), now, "BadProof"
    )

    def with_bytes(at: int, value: bytes):
        payload = good.payload
        return dataclasses.replace(good, payload=payload[:at] + value + payload[at + len(value) :])

    # Offsets of §3.2: kind, version, domains, revision, home domain, asset, amount, codecs, route id.
    for at, value in (
        (0, b"\1"), (1, b"\2"), (5, b"\1"), (9, b"\1"), (9, b"\x09"), (21, b"\2"), (22, bytes(8)), (33, b"\1"),
        (34, b"\2"), (39, b"s"), (47, b"\1"), (40, bytes(16)), (56, b"\1"), (93, b"\7"), (95, b"\x1f"), (143, b"s"),
    ):
        sc.finalize(stored, with_bytes(at, value), now, "BadPayload")
    sc.finalize(stored, dataclasses.replace(good, payload=good.payload + b"\0"), now, "BadPayload")
    sc.finalize(stored, dataclasses.replace(good, payload=good.payload[:-1]), now, "BadPayload")
    sc.finalize(stored, with_bytes(96, bytes(32)), now, "BadRecipient")
    sc.finalize(stored, with_bytes(17, b"\3"), now, "BadProof")
    sc.void_expired(1, stored, good, T0 + HOUR, "DeadlineNotReached")
    sc.finalize(stored, good, T0 + HOUR + SECOND, "DeadlinePassed")
    sc.void_expired(1, stored, good, T0 + HOUR + SECOND, "ok")
    sc.void_expired(1, stored, good, T0 + HOUR + SECOND, "AlreadyConsumed")
    sc.void_frozen(5, 1, T0 + HOUR + SECOND, "NotFrozen")
    sc.apply_control(stored, sim.control_proof(1020, 0, second.header), T0 + HOUR + SECOND, "ok")
    sc.finalize(stored, sim.message_proof(1020, 1, second.header), T0 + HOUR + SECOND, "MintingIsPaused")
    # Neither a minted nor a voided nonce can be voided again.
    for nonce, outcome in ((0, "AlreadyConsumed"), (1, "AlreadyConsumed"), (2, "ok"), (2, "AlreadyConsumed"), (2**64 - 1, "ok")):
        sc.void_frozen(nonce, 1, env.until + SECOND, outcome)
    sc.finalize(stored, sim.message_proof(1020, 1, second.header), env.until + SECOND, "CommitteeNotAccepted")
    out.append(sc)

    env = _Env(pool)
    sim = env.sim
    controls = [
        sim.control(1, 2, 0, T0 + 90 * DAY, rep(0xC1), rep(0xE1)),
        sim.control(2, 1, 1, 0, rep(0xC2), rep(0xE2)),
        sim.control(3, 1, 0, 0, rep(0xC3), rep(0xE3)),
    ]
    block = env.block(1010, T0 + 10 * SECOND, controls)
    sc = env.scenario(
        "controls", "a fast pause is clamped to its longest duration; a control applies once and never after a later one"
    )
    now = T0 + MINUTE
    stored = ("checkpoint", block.x)
    sc.submit([env.cert(block)], now, "ok")
    sc.apply_control(stored, sim.control_proof(1010, 0, block.header), now, "ok")
    assert sc.dest.state.fast_pause_until_ms == now + MAX_FAST_PAUSE_MS
    sc.apply_control(stored, sim.control_proof(1010, 0, block.header), now, "StaleControl")
    proof = sim.control_proof(1010, 2, block.header)
    sc.apply_control(stored, dataclasses.replace(proof, parliament_paused=1), now, "BadProof")
    sc.apply_control(stored, proof, now, "ok")
    sc.apply_control(stored, sim.control_proof(1010, 1, block.header), now, "StaleControl")
    out.append(sc)

    env = _Env(pool)
    sim = env.sim
    message = env.block(1090, T0 + HOUR - MINUTE, [env.transfer(0, 7, T0 + 2 * DAY)])
    key = env.block(1100, T0 + HOUR, [env.transfer(1, 8, T0 + 2 * DAY)], rotate="key", next_committee=k1)
    inside = env.block(1150, T0 + HOUR + MINUTE)
    heartbeat = env.block(1200, T0 + DAY, rotate="heartbeat")
    after = env.block(1201, T0 + DAY + SECOND, [env.transfer(2, 9, T0 + 2 * DAY)])
    more = [env.block(1201 + i, T0 + DAY + (1 + i) * SECOND) for i in range(1, 5)]
    grow = env.block(1300, T0 + DAY + HOUR, rotate="key", next_committee=seven)
    sc = env.scenario(
        "rotations",
        "a key change needs the successor's keys and a heartbeat does not; the handoff that installed the current "
        "generation stays usable, whatever else is certified, and older generations do not; a committee may grow",
    )
    now = T0 + HOUR + MINUTE
    genuine = env.cert(key, next_committee=k1)
    sc.submit([(*genuine[:3], None)], now, "BadCommittee")
    sc.submit([(*genuine[:3], k2)], now, "BadCommittee")
    sc.submit([genuine], now, "ok")
    sc.submit([genuine], now, "CommitteeNotAccepted")
    sc.finalize(("checkpoint", key.x), sim.message_proof(1090, 0, key.header), now, "ok")
    sc.submit([env.cert(inside)], now, "ok")
    now = T0 + DAY + MINUTE
    sc.submit([env.cert(heartbeat)], now, "ok")
    sc.finalize(("checkpoint", key.x), sim.message_proof(1100, 0, key.header), now, "CommitteeNotAccepted")
    # No later certificate, however many, takes the stored handoff away.
    for later in (after, *more):
        sc.submit([env.cert(later)], now, "ok")
    sc.finalize(("checkpoint", key.x), sim.message_proof(1100, 0, key.header), now, "CommitteeNotAccepted")
    sc.finalize(("checkpoint", heartbeat.x), sim.message_proof(1100, 0, heartbeat.header), now, "ok")
    sc.finalize(("checkpoint", after.x), sim.message_proof(1201, 0, after.header), now, "ok")
    now = T0 + DAY + 2 * HOUR
    sc.submit([env.cert(grow, next_committee=seven)], now, "ok")
    sc.submit([env.cert(env.block(1301, now - MINUTE))], now, "ok")
    out.append(sc)
    assert message.header.height == 1090

    env = _Env(pool, most)
    sc = env.scenario("largest_committee", "31 validators, 21 of which sign")
    sc.submit([env.cert(env.block(1001, T0 + SECOND))], T0 + MINUTE, "ok")
    out.append(sc)

    env = _Env(pool)
    late = env.block(1100, T0 + HOUR, rotate="key", next_committee=k1, validity_ms=DAY)
    sc = env.scenario("expired_successor", "a rotation whose successor already expired applies and stops the route")
    sc.submit([env.cert(late, next_committee=k1)], T0 + 3 * DAY, "ok")
    sc.submit([env.cert(env.block(1101, T0 + HOUR + SECOND))], T0 + 3 * DAY, "CommitteeNotAccepted")
    sc.void_frozen(0, 1, T0 + 3 * DAY, "ok")
    out.append(sc)

    for name, description, build in (
        ("latch_conflict", "two certified headers at one height stop the route for good", lambda e: (
            e.cert(e.block(1010, T0 + 10 * SECOND)), e.forged(1010, T0 + 11 * SECOND, k0))),
        ("latch_below_start", "a certificate of the current generation below its start stops the route", lambda e: (
            e.cert(e.block(1010, T0 + 10 * SECOND)), e.forged(999, T0, k0))),
        ("latch_late_handoff", "a handoff below a height its generation already certified stops the route", lambda e: (
            e.forged(1101, T0 + 11 * SECOND, k0),
            e.cert(e.block(1100, T0 + 10 * SECOND, rotate="key", next_committee=k1), next_committee=k1))),
    ):
        env = _Env(pool)
        one, two = build(env)
        sc = env.scenario(name, description)
        sc.submit([one], T0 + MINUTE, "ok")
        sc.submit([two], T0 + MINUTE, "ok")
        assert sc.dest.state.equivocated
        sc.submit([one], T0 + 2 * MINUTE, "Equivocated")
        sc.void_frozen(0, 1, T0 + 2 * MINUTE, "ok")
        out.append(sc)

    env = _Env(pool)
    block = env.block(1010, T0 + 10 * SECOND)
    genuine = env.cert(block)
    cert = genuine[0]
    sc = env.scenario(
        "refused_certificates",
        "malformed headers, signer sets and signatures are refused; an unchanged certificate of a stored header "
        "needs no signature check",
    )
    now = T0 + MINUTE

    def header(at: int, value: int) -> bytes:
        data = bytearray(cert.header)
        data[at] = value
        return bytes(data)

    for at, value in ((0, 0), (16, 0xA2), (64, 0), (64, 3), (64, 5), (68, 1), (69, 1), (108, 1), (148, 0), (188, 1)):
        sc.submit([_changed(genuine, f"header_{at}_{value}", header=header(at, value))], now, "BadHeader")
    sc.submit([_changed(genuine, "generation", header=header(148, 6))], now, "CommitteeNotAccepted")
    sc.submit([_changed(genuine, "root", header=header(150, cert.header[150] ^ 1))], now, "CommitteeNotAccepted")
    for signers in (0, 0b0011, 0b1111, 0b1_0011):
        qc = cert.qc[:112] + be32(signers)
        sc.submit([_changed(genuine, f"signers_{signers}", qc=qc)], now, "BadCertificate")
    sc.submit([_changed(genuine, "other_signers", qc=cert.qc[:112] + be32(0b1110 if cert.qc[115] != 14 else 7))], now, "BadSignature")
    for at in (0, 8, 40, 48, 80):
        qc = bytearray(cert.qc)
        qc[at] ^= 1
        sc.submit([_changed(genuine, f"qc_{at}", qc=bytes(qc))], now, "BadSignature")
    sc.submit([_changed(genuine, "time", header=header(63, cert.header[63] ^ 1))], now, "BadSignature")
    sc.submit([_changed(genuine, "identity", signature_ton=b"\xc0" + bytes(95))], now, "BadSignature")
    sc.submit([_changed(genuine, "flags", signature_ton=bytes([cert.signature_ton[0] & 0x7F]) + cert.signature_ton[1:])], now, "BadSignature")
    sc.submit([_changed(genuine, "negated", signature_ton=bytes([cert.signature_ton[0] ^ 0x20]) + cert.signature_ton[1:])], now, "BadSignature")
    sc.submit([env.cert(block, label="other_instance", signed_instance=rep(0x78))], now, "BadSignature")
    sc.submit([genuine], now, "ok")
    sc.submit([_changed(genuine, "cheap_identity", signature_ton=b"\xc0" + bytes(95))], now, "BadSignature")
    sc.submit([genuine], now, "NothingToDo")
    out.append(sc)
    return out, committees


def _burn_address(route: bytes, owner: bytes, nonce: int) -> bytes:
    """Account of a burn record: each owner numbers their own burns."""
    return program_address([b"burn", route, owner, be64(nonce)], PROGRAM)[0]


def _burn_rows(route: bytes) -> list[dict]:
    rows, now = [], T0 + MINUTE
    for nonce, amount, account in ((0, 1, TAIRA_ACCOUNT), (7, 2**64 - 1, b"\xff"), (2**64 - 2, 10**9, rep(0x5A, 1024))):
        payload = encode_payload(
            Payload(SOLANA.domain, 0, nonce, REVISION, 0, amount, SOLANA.account_codec, RECIPIENT, 3, account, SOLANA.route_id)
        )
        burned = message_id(SOLANA, TAIRA, NETWORK_ID, payload)
        rows.append(
            {
                "now_ms": now,
                "nonce": str(nonce),
                "amount": str(amount),
                "sender": hx(RECIPIENT),
                "recipient": hx(account),
                "payload": hx(payload),
                "message_id": hx(burned),
                "record": hx(solana_record(b"SCCPBRN1", route, now, burned, payload)),
            }
        )
    return rows


def build() -> dict:
    """The complete `solana_v1.json` document."""
    pool = CertificatePool()
    recorded, committees = scenarios(pool)
    messages = [bytes(32), rep(0xFF), *(sha256(b"sccp solana hash", bytes([i])) for i in range(6))]
    encoded = params(committee(40).root, T0 + VALIDITY)
    word, bump = route_address(encoded)
    mint, mint_bump = program_address([b"mint", word], PROGRAM)
    inbound, _ = program_address([b"inbound", word, be64(1)], PROGRAM)
    checkpoint, _ = program_address([b"checkpoint", word, be64(START)], PROGRAM)
    probe = rep(0x42)
    return {
        "schema": "iroha.sccp.solana.v1",
        "spec": "specs/sccp.md §5.6",
        "generator": "python3 scripts/sccp_reference/solana.py --write (Python 3.10+)",
        "conventions": "points are uncompressed big-endian, field elements of G2 as c1 ‖ c0. `hints` is one valid "
        "choice: the negative of either square root is as good. A scenario deploys the route of its `deployment` and "
        "runs its steps in order, as in committee_transitions_v1.json; a certificate carries the compressed signature "
        "and `next_keys` names the successor committee sent with it. `expected.record` and `record` are the whole data "
        "of the account that the instruction leaves for Taira; `consumed` lists the nonces with a mint or void record.",
        "hash_to_g2": [
            {"message": hx(m), "hints": hx(hints(m)), "point": hx(encode_fp2(p[0]) + encode_fp2(p[1]))}
            for m, p in ((m, hash_to_g2(m)) for m in messages)
        ],
        "addresses": {
            "program": hx(PROGRAM),
            "params": hx(encoded),
            "route": hx(word),
            "route_bump": bump,
            "mint": hx(mint),
            "mint_bump": mint_bump,
            "inbound_1": hx(inbound),
            f"checkpoint_{START}": hx(checkpoint),
            "burn_7": hx(_burn_address(word, RECIPIENT, 7)),
        },
        "transfer_leaf": {"message_id": hx(probe), "destination": hx(word), "leaf": hx(transfer_leaf(probe, word))},
        "burns": _burn_rows(word),
        "committees": {name: c.as_json() for name, c in committees.items()},
        "certificates": {
            cid: {
                "label": e["label"],
                "qc": e["evm"]["qc"],
                "header": e["evm"]["header"],
                "signature": e["ton"]["signature"],
            }
            for cid, e in pool.entries.items()
        },
        "scenarios": [s.as_json() for s in recorded],
    }
