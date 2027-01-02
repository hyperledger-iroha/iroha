#!/usr/bin/env python3
"""A stand-in for Nexus in the validator test: one JSON request and one JSON answer per line.

Every byte comes from the dependency-free Python reference (`scripts/sccp_reference`), so the
Solana program is checked against an implementation that shares no code with it.
"""
import base64
import json
import sys
from functools import lru_cache
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[4] / "scripts"))
from sccp_reference import bls12_381 as curve  # noqa: E402
from sccp_reference import bls_sig, finality, merkle, payload  # noqa: E402

TARGET = payload.SOLANA_TESTNET
blocks: dict[int, list[bytes]] = {}


@lru_cache(None)
def committee(first: int, size: int):
    """`size` test keys in committee order, with their secret keys."""
    secrets = [bls_sig.keygen(bytes([i, 0x5C] * 16)) for i in range(first, first + size)]
    pairs = sorted((bls_sig.sk_to_pk(sk), sk) for sk in secrets)
    return [pk for pk, _ in pairs], [sk for _, sk in pairs]


def history(upto: int) -> list[bytes]:
    return [merkle.history_leaf(h, merkle.tree_root(leaves), len(leaves))
            for h, leaves in sorted(blocks.items()) if h <= upto]


def certificate(r: dict) -> dict:
    keys, secrets = committee(*r["committee"])
    leaves = blocks.get(r["height"], [])
    past = history(r["height"])
    header = finality.FinalityHeader(
        network_id=bytes.fromhex(r["network"]),
        height=r["height"],
        timestamp_ms=r["timestamp_ms"],
        flags=finality.FLAG_ACTIVE | (finality.FLAG_ROTATION if r.get("next") else 0),
        message_count=len(leaves),
        sccp_root=merkle.tree_root(leaves) if leaves else bytes(32),
        history_size=len(past),
        history_root=merkle.history_root(past) if past else bytes(32),
        generation=r["generation"],
        committee_root=finality.committee_root(keys),
        validity_ms=r["validity_ms"] if r.get("next") else 0,
        next_committee_root=finality.committee_root(committee(*r["next"])[0]) if r.get("next") else bytes(32),
    )
    x = header.encode()
    finality.parse_header(x)
    n = len(keys)
    indices = list(range(n))[-finality.quorum(n):]
    body = bytes([r.get("salt", 0)]) * 32
    qc = finality.QcFixed(3, b"\x22" * 32, 0, bytes([r["height"] % 256]) * 32, body,
                          finality.signers_from_indices(indices))
    preimage = finality.commit_preimage(bytes.fromhex(r["instance"]), 3, b"\x22" * 32, r["height"], 0,
                                        qc.block_hash, finality.result_r(x, body))
    m = finality.commit_message(preimage)
    # Every signer signs the same message, so the aggregate is one signature of the key sum.
    signature = bls_sig.sign(sum(secrets[i] for i in indices) % curve.R, m)
    return {"qc": qc.encode().hex(), "header": x.hex(), "signature": signature.hex(), "message": m.hex()}


def transfer(r: dict) -> dict:
    data = payload.outbound_payload(TARGET, r["nonce"], 1, r["deadline_ms"], r["amount"],
                                    b"\x5a" * 50, bytes.fromhex(r["recipient"]))
    mid = payload.message_id(payload.TAIRA, TARGET, bytes.fromhex(r["network"]), data)
    leaf = merkle.transfer_leaf(mid, bytes.fromhex(r["destination"]))
    return {"payload": data.hex(), "leaf": leaf.hex(), "id": mid.hex()}


def control(r: dict) -> dict:
    fields = (r["nonce"], r["track"], r["paused"], r["fast_pause_until_ms"], b"\xc1" * 32, b"\xe1" * 32)
    leaf = merkle.control_leaf(bytes.fromhex(r["network"]), TARGET, bytes.fromhex(r["destination"]), 1, *fields)
    head = (fields[0].to_bytes(8, "big") + bytes(fields[1:3]) + fields[3].to_bytes(8, "big") + fields[4] + fields[5])
    return {"head": head.hex(), "leaf": leaf.hex()}


def block(r: dict) -> dict:
    blocks[r["height"]] = [bytes.fromhex(x) for x in r["leaves"]]
    return {}


def proof(r: dict) -> dict:
    """`u32 leaf_index ‖ path ‖ block reference` of a leaf under the certificate of height `at`."""
    leaves, at = blocks[r["height"]], r["at"]
    path = merkle.tree_path(leaves, r["index"])
    index, siblings = 0, []
    if at != r["height"]:
        index = sorted(blocks).index(r["height"])
        siblings = merkle.tree_path(history(at), index)
    encode = lambda p: bytes([len(p)]) + b"".join(p)
    data = (r["index"].to_bytes(4, "big") + encode(path) + r["height"].to_bytes(8, "big")
            + merkle.tree_root(leaves) + len(leaves).to_bytes(4, "big") + index.to_bytes(8, "big") + encode(siblings))
    return {"proof": data.hex()}


def bundle(r: dict) -> dict:
    """The answer of Torii's `GET /v1/sccp/messages/{id}/proof` for a transfer."""
    raw = bytes.fromhex(proof(r)["proof"])
    at = 4

    def path() -> list[list[int]]:
        nonlocal at
        count, at = raw[at], at + 1
        siblings = [list(raw[at + 32 * i:at + 32 * i + 32]) for i in range(count)]
        at += 32 * count
        return siblings

    siblings = path()
    root = list(raw[at + 8:at + 40])
    index = int.from_bytes(raw[at + 44:at + 52], "big")
    at += 52
    certified = certificate(r["certificate"])
    return {
        "message_id": list(bytes.fromhex(r["id"])), "payload": base64.b64encode(bytes.fromhex(r["payload"])).decode(),
        "deadline_ms": r["deadline_ms"], "leaf_index": r["index"], "path": siblings,
        "block": {"height": r["height"], "sccp_root": root, "message_count": len(blocks[r["height"]]),
                  "history_index": index, "history_path": path()},
        "certificate": {
            "height": r["at"], "qc": list(bytes.fromhex(certified["qc"])), "header": list(bytes.fromhex(certified["header"])),
            "aggregate_signature": list(bytes.fromhex(certified["signature"])),
            "committee": [list(key) for key in committee(*r["certificate"]["committee"])[0]],
        },
    }


def keys(r: dict) -> dict:
    ks = committee(*r["committee"])[0]
    return {"keys": b"".join(ks).hex(), "root": finality.committee_root(ks).hex()}


def inbound(r: dict) -> dict:
    """What Taira computes from the payload of a burn."""
    data = bytes.fromhex(r["payload"])
    p = payload.decode_payload(data)
    return {"nonce": str(p.nonce), "amount": str(p.amount), "sender": p.sender.hex(), "recipient": p.recipient.hex(),
            "id": payload.message_id(TARGET, payload.TAIRA, bytes.fromhex(r["network"]), data).hex()}


def verify(r: dict) -> dict:
    """Check a signature of Solana's validators."""
    return {"valid": bls_sig.verify(bytes.fromhex(r["key"]), bytes.fromhex(r["message"]), bytes.fromhex(r["signature"]))}


HANDLERS = {f.__name__: f for f in (certificate, transfer, control, block, proof, bundle, keys, inbound, verify)}
for line in sys.stdin:
    request = json.loads(line)
    print(json.dumps(HANDLERS[request["op"]](request)), flush=True)
