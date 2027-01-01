#!/usr/bin/env python3
"""Runs the SCCP program on a local Solana validator and prints the compute units of each call.

Usage: local_validator.py PROGRAM.so VALIDATOR_BINARY [REPORT.json]   (Python 3.10+ with `cryptography`)

It starts a validator of its own in a temporary folder on local ports, makes the program final, creates a route, submits a
certificate of a throwaway committee, mints, burns, voids, pauses, rotates and stops the route, and
checks the balances and the records. Certificates come from the Python reference (`scripts/sccp_reference`). The
validator needs the BLS12-381 syscalls (Agave 4.0 or later), and it reads the token metadata
program from a public mainnet endpoint.
"""

from __future__ import annotations

import base64
import json
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives.serialization import Encoding, PublicFormat

ROOT = next(p for p in Path(__file__).resolve().parents if (p / "scripts/sccp_reference").is_dir())
sys.path.insert(0, str(ROOT / "scripts"))
from sccp_reference import vectors_solana as V  # noqa: E402
from sccp_reference.common import be32, be64, sha256  # noqa: E402
from sccp_reference.finality import commit_message, commit_preimage, result_r  # noqa: E402
from sccp_reference.keccak import keccak256  # noqa: E402
from sccp_reference.payload import SOLANA, TAIRA, message_id  # noqa: E402
from sccp_reference.solana_hash import _base58 as unbase58, hints  # noqa: E402
from sccp_reference.taira import TairaSim  # noqa: E402

RPC = "http://127.0.0.1:18899"
SYSTEM = bytes(32)
TOKEN = unbase58("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA")
METADATA_NAME = "metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s"
METADATA = unbase58(METADATA_NAME)
ASSOCIATED = unbase58("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL")
LOADER = unbase58("BPFLoaderUpgradeab1e11111111111111111111111")
BUDGET = unbase58("ComputeBudget111111111111111111111111111111")
LIMIT = 1_400_000
STARTED = time.time()


def base58(data: bytes) -> str:
    digits, value = "", int.from_bytes(data, "big")
    while value:
        value, rest = divmod(value, 58)
        digits = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"[rest] + digits
    return "1" * (len(data) - len(data.lstrip(b"\0"))) + digits


def rpc(method: str, *params):
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).encode()
    request = urllib.request.Request(RPC, body, {"Content-Type": "application/json"})
    answer = json.load(urllib.request.urlopen(request, timeout=10))
    if "error" in answer:
        raise RuntimeError(f"{method}: {json.dumps(answer['error'])[:1500]}")
    return answer["result"]


class Key:
    def __init__(self, label: bytes):
        self.secret = Ed25519PrivateKey.from_private_bytes(sha256(b"sccp local validator " + label))
        self.key = self.secret.public_key().public_bytes(Encoding.Raw, PublicFormat.Raw)


def short(value: int) -> bytes:
    out = b""
    while value > 127:
        out, value = out + bytes([value & 127 | 128]), value >> 7
    return out + bytes([value])


def transaction(signers: list[Key], calls: list[tuple[bytes, list[tuple[bytes, str]], bytes]]) -> bytes:
    """A legacy transaction. An account use is `(key, flags)` with flags from `s` and `w`."""
    flags: dict[bytes, set[str]] = {signers[0].key: {"s", "w"}}
    for program, uses, _ in calls:
        for key, use in uses:
            flags.setdefault(key, set()).update(use)
        flags.setdefault(program, set())
    order = sorted(flags, key=lambda k: (k != signers[0].key, "s" not in flags[k], "w" not in flags[k]))
    signed = [k for k in order if "s" in flags[k]]
    assert signed == [s.key for s in sorted(signers, key=lambda s: order.index(s.key))], "signers"
    header = bytes([len(signed), sum("w" not in flags[k] for k in signed), sum(not flags[k] for k in order)])
    message = header + short(len(order)) + b"".join(order) + unbase58(rpc("getLatestBlockhash")["value"]["blockhash"])
    message += short(len(calls))
    for program, uses, data in calls:
        message += bytes([order.index(program)]) + short(len(uses)) + bytes(order.index(k) for k, _ in uses)
        message += short(len(data)) + data
    by_key = {s.key: s for s in signers}
    return short(len(signed)) + b"".join(by_key[k].secret.sign(message) for k in signed) + message


class Client:
    def __init__(self, program: bytes, payer: Key):
        self.program, self.payer, self.report = program, payer, {}

    def send(self, label: str, uses, data: bytes, signers=(), error: int | None = None, program: bytes | None = None) -> None:
        budget = (BUDGET, [], b"\x02" + LIMIT.to_bytes(4, "little"))
        raw = transaction([self.payer, *signers], [budget, (program or self.program, uses, data)])
        assert len(raw) <= 1232, f"{label}: {len(raw)} bytes"
        text = base64.b64encode(raw).decode()
        seen = rpc("simulateTransaction", text, {"encoding": "base64", "commitment": "confirmed"})["value"]
        self.report[label] = {"units": seen["unitsConsumed"], "bytes": len(raw), "error": seen["err"]}
        print(f"{time.time() - STARTED:6.1f}s {label:36} {seen['unitsConsumed']:>9} units {len(raw):>5} bytes  {seen['err'] or 'ok'}", flush=True)
        if error is not None:
            assert seen["err"] == {"InstructionError": [1, {"Custom": error}]}, seen
            return
        assert seen["err"] is None, "\n".join([str(seen["err"]), *(seen["logs"] or [])])
        signature = rpc("sendTransaction", text, {"encoding": "base64", "preflightCommitment": "confirmed"})
        for _ in range(100):
            status = rpc("getSignatureStatuses", [signature])["value"][0]
            if status and status["confirmationStatus"] != "processed":
                assert status["err"] is None, status
                return
            time.sleep(0.2)
        raise AssertionError(f"{label}: not confirmed")

    def run(self, label: str, uses, data: bytes, error: int | None = None) -> None:
        """Runs an instruction that does not fit one transaction through a buffer."""
        buffer = self.address(b"buffer", self.payer.key, b"\0")
        for at in range(0, len(data), 800):
            head = b"\x07\0" + len(data).to_bytes(2, "big") + at.to_bytes(2, "big")
            self.send(f"{label}, part {at // 800}", [(self.payer.key, "sw"), (buffer, "w"), (SYSTEM, "")], head + data[at : at + 800])
        self.send(label, [(self.payer.key, "s"), (buffer, ""), *uses], b"\x09\0", error=error)
        self.send(f"{label}, close", [(self.payer.key, "sw"), (buffer, "w")], b"\x08\0")

    def address(self, *seeds: bytes) -> bytes:
        return V.program_address(list(seeds), self.program)[0]


def account(key: bytes) -> bytes | None:
    value = rpc("getAccountInfo", base58(key), {"encoding": "base64", "commitment": "confirmed"})["value"]
    return value and base64.b64decode(value["data"][0])


def certificate(entry: tuple) -> bytes:
    (cert, _, _, following), qc = entry, entry[0].qc
    number = lambda at: int.from_bytes(qc[at : at + 8], "big")  # noqa: E731
    height, result = int.from_bytes(cert.header[48:56], "big"), result_r(cert.header, qc[80:112])
    signed = commit_preimage(V.INSTANCE, number(0), qc[8:40], height, number(40), qc[48:80], result)
    data = qc + cert.header + cert.signature_ton + hints(commit_message(signed))
    return b"\x01" + data + (b"".join(following.keys) if following else b"")


def proven(tag: int, header: bytes, proof) -> bytes:
    block = proof.block
    return b"".join(
        [bytes([tag]), header, be32(proof.leaf_index), bytes([len(proof.path)]), *proof.path, be64(block.height), block.sccp_root,
         be32(block.message_count), be64(block.history_index), bytes([len(block.history_path)]), *block.history_path, proof.payload]
    )


def controlled(header: bytes, proof) -> bytes:
    """The data of a pause control, built from the bytes of its message proof."""
    fields = b"".join(
        [be64(proof.control_nonce), bytes([proof.track, proof.parliament_paused]), be64(proof.fast_pause_until_ms), proof.certificate_id, proof.effect_hash]
    )
    block = proof.block
    return b"".join(
        [b"\x05", header, fields, be32(proof.leaf_index), bytes([len(proof.path)]), *proof.path, be64(block.height), block.sccp_root,
         be32(block.message_count), be64(block.history_index), bytes([len(block.history_path)]), *block.history_path]
    )


def scenario(client: Client) -> None:
    now = int(time.time() * 1000)
    # The validator's clock follows its slots and may run a little behind this computer.
    start, first = now - 10 * V.MINUTE, V.committee(40)
    params = V.params(first.root, start + V.VALIDITY)
    route = client.address(b"route", keccak256(b"SCCP/SOLANA/ROUTE/V1", params))
    mint = client.address(b"mint", route)
    sim = TairaSim(V.NETWORK_ID, V.INSTANCE, SOLANA, route)
    sim.start(V.GENERATION, first, V.START, start, V.VALIDITY)
    payer, holder = client.payer, Key(b"holder")

    def checkpoint(height: int) -> bytes:
        return client.address(b"checkpoint", route, be64(height))

    def cert(block, following=None):
        return (sim.certify(block.header, block.generation.committee), "", "", following)

    program_data = V.program_address([client.program], LOADER)[0]
    described = V.program_address([b"metadata", METADATA, mint], METADATA)[0]
    init = [(payer.key, "sw"), (route, "w"), (mint, "w"), (described, "w"), (program_data, ""), (TOKEN, ""), (METADATA, ""), (SYSTEM, "")]
    client.send("init, not final", init, b"\0" + params + b"".join(first.keys), error=3)
    # `SetAuthority` without a new authority makes the program final.
    client.send("make final", [(program_data, "w"), (payer.key, "s")], (4).to_bytes(4, "little"), program=LOADER)
    client.send("init", init, b"\0" + params + b"".join(first.keys))
    assert b"Taira XOR" in account(described)
    client.send("init again", init, b"\0" + params + b"".join(first.keys), error=4)
    transfers = [sim.transfer(0, 5 * 10**9, now + V.DAY, holder.key), sim.transfer(1, 1, now - V.MINUTE, holder.key)]
    block = sim.block(1010, start + V.MINUTE, transfers)
    genuine = certificate(cert(block))
    forged = bytearray(genuine)
    forged[1 + 116 + 63] ^= 1

    def submit(height: int):
        return [(payer.key, "sw"), (route, "w"), (checkpoint(height), "w"), (SYSTEM, "")]

    client.send("submit, forged", submit(1010), bytes(forged), error=11)
    other = certificate((sim.certify(block.header, V.committee(41)), "", "", None))
    client.send("submit, other signers", submit(1010), other, error=10)
    client.send("submit, 4 validators", submit(1010), genuine)
    client.send("submit again", submit(1010), genuine, error=14)
    stored = account(checkpoint(1010))
    assert stored[:40] == b"SCCPCKP1" + route and stored[48:] == be64(1010) + keccak256(block.x) + bytes(48)
    assert abs(int.from_bytes(stored[40:48], "big") - now) < 5 * V.MINUTE

    tokens = V.program_address([holder.key, TOKEN, mint], ASSOCIATED)[0]
    minted, voided = (client.address(b"inbound", route, be64(nonce)) for nonce in (0, 1))
    uses = [(payer.key, "sw"), (route, "w"), (checkpoint(1010), ""), (minted, "w"), (mint, "w"), (tokens, "w"), (holder.key, ""), (TOKEN, ""), (ASSOCIATED, ""), (SYSTEM, "")]
    message = proven(2, block.x, sim.message_proof(1010, 0, block.header))
    client.send("finalize", uses, message)
    client.send("finalize again", uses, message, error=22)
    assert balance(tokens) == 5 * 10**9
    client.send("void_expired", [(payer.key, "sw"), (route, "w"), (checkpoint(1010), ""), (voided, "w"), (SYSTEM, "")], proven(3, block.x, sim.message_proof(1010, 1, block.header)))

    for key, magic, nonce in ((minted, b"SCCPMNT1", 0), (voided, b"SCCPVOD1", 1)):
        stored, payload = account(key), sim.message_proof(1010, nonce, block.header).payload
        assert stored[:40] == magic + route
        assert stored[48:] == be64(nonce) + message_id(TAIRA, SOLANA, V.NETWORK_ID, payload)
    record = client.address(b"burn", route, holder.key, be64(0))
    burn = [(payer.key, "sw"), (holder.key, "s"), (route, "w"), (mint, "w"), (tokens, "w"), (record, "w"), (TOKEN, ""), (SYSTEM, "")]
    client.send("transfer_to_taira", burn, b"\x06" + be64(2 * 10**9) + be64(0) + b"taira-account-bytes", signers=[holder])
    client.send("transfer_to_taira again", burn, b"\x06" + be64(1) + be64(0) + b"taira-account-bytes", signers=[holder], error=29)
    assert balance(tokens) == 3 * 10**9
    stored = account(record)
    assert stored[:40] == b"SCCPBRN1" + route
    assert stored[48:80] == message_id(SOLANA, TAIRA, V.NETWORK_ID, stored[80:])

    late = sim.transfer(2, 10**9, now + V.DAY, holder.key)
    held = sim.block(1020, start + V.MINUTE + V.SECOND, [sim.control(1, 1, 1, 0, bytes([0xC1]) * 32, bytes([0xE1]) * 32), late])
    freed = sim.block(1030, start + V.MINUTE + 2 * V.SECOND, [sim.control(2, 1, 0, 0, bytes([0xC2]) * 32, bytes([0xE2]) * 32)])
    uses[2], uses[3] = (checkpoint(1020), ""), (client.address(b"inbound", route, be64(2)), "w")
    message = proven(2, held.x, sim.message_proof(1020, 1, held.header))
    client.send("submit, with a pause", submit(1020), certificate(cert(held)))
    client.send("apply_control, pause", [(route, "w"), (checkpoint(1020), "")], controlled(held.x, sim.control_proof(1020, 0, held.header)))
    client.send("finalize while paused", uses, message, error=16)
    client.send("submit, with a resume", submit(1030), certificate(cert(freed)))
    client.send("apply_control, resume", [(route, "w"), (checkpoint(1030), "")], controlled(freed.x, sim.control_proof(1030, 0, freed.header)))
    client.send("apply_control, old pause", [(route, "w"), (checkpoint(1020), "")], controlled(held.x, sim.control_proof(1020, 0, held.header)), error=25)
    client.send("finalize after the pause", uses, message)
    assert balance(tokens) == 4 * 10**9

    middle, most = V.committee(60, 7), V.committee(70, 31)
    grow = sim.block(1100, start + 2 * V.MINUTE, rotate="key", next_committee=middle)
    client.run("submit, new keys", submit(1100), certificate(cert(grow, middle)))
    grow = sim.block(1200, start + 3 * V.MINUTE, rotate="key", next_committee=most)
    client.run("submit, 7 validators, 31 new keys", submit(1200), certificate(cert(grow, most)))
    last = sim.block(1201, start + 4 * V.MINUTE)
    client.run("submit, 31 validators", submit(1201), certificate(cert(last)))

    # A second header of the same height under the same committee stops the route for good.
    frozen = [(payer.key, "sw"), (route, "w"), (client.address(b"inbound", route, be64(9)), "w"), (SYSTEM, "")]
    client.send("void_frozen, live route", frozen, b"\x04" + be64(9), error=27)
    twin = bytearray(last.x)
    twin[56:64] = be64(int.from_bytes(twin[56:64], "big") + 1)
    client.run("submit, conflicting header", submit(1201), certificate((sim.certify(bytes(twin), most), "", "", None)))
    client.send("submit after the conflict", submit(1010), genuine, error=13)
    client.send("void_frozen", frozen, b"\x04" + be64(9))
    stored = account(client.address(b"inbound", route, be64(9)))
    assert stored[:40] == b"SCCPVOD1" + route and stored[48:] == be64(9) + bytes(32)
    assert max(row["units"] for row in client.report.values()) < LIMIT


def balance(tokens: bytes) -> int:
    return int.from_bytes(account(tokens)[64:72], "little")


def main() -> int:
    program, validator = Path(sys.argv[1]).resolve(), sys.argv[2]
    client, name = Client(sha256(b"sccp local program"), Key(b"payer")), base58(sha256(b"sccp local program"))
    with tempfile.TemporaryDirectory(prefix="sccp-solana-") as folder:
        command = [validator, "--reset", "--quiet", "--ledger", folder + "/ledger", "--bind-address", "127.0.0.1", "--rpc-port", "18899",
                   "--faucet-port", "19900", "--gossip-port", "18801", "--dynamic-port-range", "18802-18899", "--upgradeable-program", name, str(program), base58(client.payer.key),
                   "--url", "https://api.mainnet-beta.solana.com", "--clone-upgradeable-program", METADATA_NAME]
        with open(folder + "/out", "wb") as out:
            process = subprocess.Popen(command, stdout=out, stderr=out)
        try:
            for _ in range(120):
                if process.poll() is not None:
                    raise SystemExit(Path(folder, "out").read_text()[-2000:])
                try:
                    if rpc("getHealth") == "ok" and rpc("getSlot") > 2:
                        break
                except (OSError, RuntimeError):
                    pass
                time.sleep(0.5)
            print(f"{time.time() - STARTED:6.1f}s validator", rpc("getVersion")["solana-core"], "program", len(program.read_bytes()), "bytes")
            signature = rpc("requestAirdrop", base58(client.payer.key), 100 * 10**9)
            while not (rpc("getSignatureStatuses", [signature])["value"][0] or {}).get("confirmationStatus") in ("confirmed", "finalized"):
                time.sleep(0.2)
            scenario(client)
        finally:
            process.terminate()
            process.wait(20)
    if len(sys.argv) > 3:
        Path(sys.argv[3]).write_text(json.dumps(client.report, indent=1) + "\n")
    print("all steps gave the expected result")
    return 0


if __name__ == "__main__":
    sys.exit(main())
